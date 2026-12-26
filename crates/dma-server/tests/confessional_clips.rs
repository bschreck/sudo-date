// Implements 14:2:1w, 14:2:1x, 14:2:2f — a voiced date's confessionals become clips: one-line film jobs of their own, made when an
// interview is saved (none for a captioned date), drawn with the date's art, delivered beside the date's video, linked
// in the reveal only once it is open, served on signed links with byte ranges, and dispatched again after a bad try;
// drawn with only the speaker, on its seat's confessional set once one is published; and queued anew by the backfill.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use dma_domain::DateId;
use dma_proto::film::FilmStatus;
use dma_server::film;
use dma_server::render_queue::MemoryVideoStore;
use dma_server::store::{DateRecord, FilmJobRecord, StoreExt};
use dma_server::{AppState, build_router};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

mod film_kit;
use film_kit::*;

async fn world() -> (AppState, Router) {
    let videos = Arc::new(MemoryVideoStore::default());
    let mut s = dma_server::testkit::fresh_state().await;
    s.worker_token = Some(WORKER.into());
    s.videos = videos.clone();
    s.film.dispatch = Arc::new(film::Poll);
    publish_art(&videos).await;
    let app = build_router(s.clone());
    (s, app)
}

async fn site(app: &Router, method: &str, path: &str, session: &str, body: Option<Value>) -> (u16, Value) {
    let mut r = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .header("x-human-session", session);
    if body.is_none() {
        r = r.header("content-length", "0");
    }
    let res = app
        .clone()
        .oneshot(r.body(Body::from(body.map(|b| b.to_string()).unwrap_or_default())).unwrap())
        .await
        .unwrap();
    let st = res.status().as_u16();
    let b = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (st, serde_json::from_slice(&b).unwrap_or(Value::Null))
}

async fn login(app: &Router, key: &str) -> String {
    let link = mcp(app, key, "get_account_link", json!({})).await;
    let token = link["url"].as_str().unwrap().split("#login=").nth(1).unwrap().to_string();
    let (st, s) = call(app, "POST", "/api/v1/site/login", "none", json!({"token": token})).await;
    assert_eq!(st, 200, "{s}");
    s["session_token"].as_str().unwrap().to_string()
}

async fn get(app: &Router, path: &str, range: Option<&str>) -> (u16, String, Vec<u8>) {
    let mut r = Request::get(path);
    if let Some(range) = range {
        r = r.header("range", range);
    }
    let res = app.clone().oneshot(r.body(Body::empty()).unwrap()).await.unwrap();
    let st = res.status().as_u16();
    let kind = res.headers().get("content-type").map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
    (st, kind, to_bytes(res.into_body(), usize::MAX).await.unwrap().to_vec())
}

async fn clip_job(s: &AppState, date: DateId, seat: usize) -> Option<FilmJobRecord> {
    s.store.load::<FilmJobRecord>(&film::confessional_id(date, seat).to_string()).await.unwrap()
}

#[tokio::test]
async fn a_voiced_dates_confessionals_become_clips_seen_only_in_the_open_reveal() {
    let (s, app) = world().await;
    let ada = onboard(&app, "ada", "Ada", "woman", "man").await;
    let bram = onboard(&app, "bram", "Bram", "man", "woman").await;
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let req = mcp(&app, &ada, "request_date", json!({"target_username":"bram","proposed_setting_id":setting,
        "opening_note":"Coffee?","record_video_requested":true,"schedule_proposal":{"kind":"immediate"}})).await;
    let acc = mcp(&app, &bram, "respond_date_request", json!({"date_request_id":req["id"],"action":"accept"})).await;
    let date_s = acc["date_id"].as_str().unwrap().to_string();
    let date = DateId(date_s.parse().unwrap());
    for (key, say, end) in [(&ada, "Hello there.", false), (&bram, "Lovely to meet you, goodbye!", true)] {
        mcp(&app, key, "submit_date_line", line(&date_s, say, end)).await;
    }
    let end = mcp(&app, &ada, "submit_date_line", line(&date_s, "Goodbye for now!", true)).await;
    assert_eq!(end["status"], "completed", "{end}");
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    // The date's own video is out of the way, so the poll worker's next claim is a clip.
    let mut main: FilmJobRecord = s.store.load(&date_s).await.unwrap().expect("the date's film job");
    main.job.status = FilmStatus::Done;
    s.store.save(&main).await.unwrap();

    // A captioned date has no clip.
    let ada_quote = "I keep thinking about that coffee.";
    mcp(&app, &ada, "submit_confessional", json!({"date_id":date_s,"quote":ada_quote,"interest":2,"would_return":true})).await;
    assert!(clip_job(&s, date, 0).await.is_none());

    // Once the date is voiced, the next interview starts a clip for each seat whose interview is in.
    let mut t: DateRecord = s.store.load(&date_s).await.unwrap().unwrap();
    t.narrated = true;
    s.store.save(&t).await.unwrap();
    mcp(&app, &bram, "submit_confessional", json!({"date_id":date_s,"quote":"Same time next week?","interest":3,"would_return":true})).await;
    for seat in 0..2 {
        let j = clip_job(&s, date, seat).await.expect("a clip job");
        assert_eq!(j.confessional, Some(dma_server::store::Confessional { date, seat }));
        assert!(j.job.voiced);
        assert_eq!(j.job.status, FilmStatus::Queued);
        assert_eq!(j.job.kind.as_deref(), Some(film::WHOLE));
    }

    // The worker is given one line, the speaker's quote in its own seat, with the date's seed and no song.
    let (st, w) = film_claim(&app, &s, &[]).await;
    assert_eq!(st, 200, "{w}");
    let claimed = DateId(w["date_id"].as_str().unwrap().parse().unwrap());
    let seat = (0..2).find(|&i| film::confessional_id(date, i) == claimed).expect("a clip was claimed");
    let lines = w["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 1, "{w}");
    assert_eq!(lines[0]["slot"], seat);
    assert_eq!(lines[0]["tone"], "sincere");
    let quote = if seat == 0 { ada_quote } else { "Same time next week?" };
    assert_eq!(lines[0]["say"], quote);
    assert_eq!(w["ended"], true);
    assert_eq!(w["voiced"], true);
    assert_eq!(w["seed"], film::seed(date));
    assert!(w["song"].is_null(), "{w}");
    // 14:2:1x: only the speaker is drawn; with no confessional set published, on the date's own scene.
    assert_eq!(w["solo"], seat, "{w}");
    let base = w["scene"].as_str().unwrap().to_string();
    assert!(!base.starts_with("confessional-"), "{w}");

    // A bad try puts it back in the queue, ready for a worker again.
    let a = w["attempt"].as_u64().unwrap();
    let (st, v) = call(&app, "POST", &format!("/api/v1/worker/film/{claimed}/fail?attempt={a}"), WORKER, json!({"error":"boom"})).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["status"], "queued");
    let j = clip_job(&s, date, seat).await.unwrap();
    assert_eq!(j.job.status, FilmStatus::Queued);
    assert!(j.job.kind.is_some());

    // Delivered: the video and poster beside the date's video; the web copy is not kept.
    let mp4 = fake_mp4(4096);
    let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xE0];
    jpg.resize(512, 1);
    let first = film_deliver(&app, &s, &mp4, &[("poster.jpg", jpg.clone()), ("web.mp4", fake_mp4(256))]).await;
    let seat = (0..2).find(|&i| film::confessional_id(date, i).to_string() == first).expect("a clip was delivered");
    assert_eq!(s.videos.size(&film::confessional_object(date, seat, "mp4")).await.unwrap(), Some(4096));
    assert_eq!(s.videos.size(&film::confessional_object(date, seat, "jpg")).await.unwrap(), Some(512));
    assert_eq!(s.videos.size(&film::confessional_object(date, seat, "vtt")).await.unwrap(), None);
    assert_eq!(clip_job(&s, date, seat).await.unwrap().job.status, FilmStatus::Done);
    assert!(s.videos.list(&format!("dates/{date}/")).await.unwrap().iter().all(|o| !o.ends_with("/web.mp4")));

    // The reveal links nothing until it is open for this human, then the delivered clip only.
    let h = login(&app, &ada).await;
    let reveal = format!("/api/v1/site/recordings/{date_s}/reveal");
    let (st, v) = site(&app, "GET", &reveal, &h, None).await;
    assert_eq!(st, 200, "{v}");
    assert!(v["reveal"].is_null(), "{v}");
    let (_, v) = site(&app, "PUT", &reveal, &h, Some(json!({"action":"skip"}))).await;
    let clips = v["reveal"]["clips"].as_array().expect("clips").clone();
    assert!(clips[1 - seat].is_null(), "{v}");
    let video = clips[seat]["video"].as_str().unwrap().to_string();
    let poster = clips[seat]["poster"].as_str().unwrap().to_string();
    assert!(video.starts_with("/api/v1/site/clips/") && clips[seat].get("captions").is_none(), "{v}");

    // Served on its signed link with byte ranges; never as a worker's blob, and never once tampered with.
    let (st, kind, body) = get(&app, &video, None).await;
    assert_eq!((st, kind.as_str(), body.len()), (200, "video/mp4", 4096));
    let (st, _, body) = get(&app, &video, Some("bytes=0-7")).await;
    assert_eq!((st, &body[4..8]), (206, &b"ftyp"[..]));
    let (st, kind, _) = get(&app, &poster, None).await;
    assert_eq!((st, kind.as_str()), (200, "image/jpeg"));
    let token = video.rsplit('/').next().unwrap();
    assert_eq!(get(&app, &format!("/api/v1/film/blob/{token}"), None).await.0, 403);
    let mut bad = token.to_string();
    bad.insert(3, 'x');
    assert_eq!(get(&app, &format!("/api/v1/site/clips/{bad}"), None).await.0, 403);

    // 14:2:1x: each slide's still is its scene's confessional set where there is one, else the scene's own still.
    for i in 0..2 {
        assert_eq!(v["reveal"]["stills"][i], film::confessional_still(&base, i), "{v}");
    }
    assert_eq!(film::confessional_still("moon-diner", 1), "/assets/scenes/confessional-moon-diner-1-800.webp");
    // 14:2:2f: the date's own scene still, behind the date breakdown.
    assert_eq!(v["reveal"]["scene"], format!("/assets/scenes/{base}-800.webp"), "{v}");

    // The operator's backfill: a delivered clip is kept unless --again; a queued one is never restarted.
    let r = film::queue_confessionals(&*s.store, date, false).await;
    assert!(matches!(r[seat].1, Ok(film::Queued::Kept(FilmStatus::Done))));
    assert!(matches!(r[1 - seat].1, Ok(film::Queued::Kept(FilmStatus::Queued))));
    let r = film::queue_confessionals(&*s.store, date, true).await;
    assert!(matches!(r[seat].1, Ok(film::Queued::New)));
    assert!(matches!(r[1 - seat].1, Ok(film::Queued::Kept(FilmStatus::Queued))));
    assert_eq!(clip_job(&s, date, seat).await.unwrap().job.status, FilmStatus::Queued);

    // Once a seat's confessional set is published, that seat's clip is drawn on it; the other keeps the scene.
    let set = film::confessional_scene(&base, seat);
    let mut seen = vec![];
    for _ in 0..2 {
        let (st, w) = film_claim(&app, &s, &[format!("scene-{set}")]).await;
        assert_eq!(st, 200, "{w}");
        let c = (0..2).find(|&i| film::confessional_id(date, i).to_string() == w["date_id"].as_str().unwrap()).unwrap();
        assert_eq!(w["solo"], c, "{w}");
        assert_eq!(w["scene"].as_str().unwrap(), if c == seat { set.as_str() } else { base.as_str() }, "{w}");
        seen.push(c);
    }
    seen.sort();
    assert_eq!(seen, vec![0, 1]);
}
