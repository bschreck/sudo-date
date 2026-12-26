// Implements 13:14:5i, 13:14:5j, 13:14:5m, 13:14:5k, 13:14:5l, 13:14:10m — the film renderer drawing during the date: a
// scripted two-agent date whose video is delivered within a minute of its last line, the same for a voiced date
// spoken by a fake ElevenLabs in runs as it goes, a try that dies after the first run resumed by the next from that
// run, and a date with no worker during it drawn whole afterwards by a poll worker; each delivered with the reel's
// files.
// The film worker runs in process for each ticket, against the server on a socket; on the Firestore emulator when
// FIRESTORE_EMULATOR_HOST is set (deploy/firestore-emulator.sh --test film_live), else in memory.
use axum::Router;
use dma_domain::DateId;
use dma_proto::film::{FilmPurpose, FilmStatus};
use dma_proto::turn::RenderStatus;
use dma_server::film::{self, Dispatch, Poll};
use dma_server::render_queue::{MemoryVideoStore, VideoStore};
use dma_server::store::{RenderJobRecord, StoreExt, TxExt};
use dma_server::{AppState, build_router};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

mod film_kit;
use film_kit::*;

/// Starts a film worker in process for each ticket, or (`manual`) only keeps the tickets.
#[derive(Default)]
struct Workers {
    base: Mutex<String>,
    root: Mutex<PathBuf>,
    kinds: Mutex<Vec<String>>,
    tickets: Mutex<Vec<String>>,
    manual: bool,
    /// A voiced date's workers speak through a fake ElevenLabs recording here (13:14:10m).
    speech: Option<dma_film::fixture::FakeCalls>,
}
#[async_trait::async_trait]
impl Dispatch for Workers {
    async fn start(&self, kind: &str, _id: DateId, ticket: &str) -> dma_server::Result<()> {
        self.kinds.lock().unwrap().push(kind.to_string());
        self.tickets.lock().unwrap().push(ticket.to_string());
        if !self.manual {
            let (base, root, t) = (
                self.base.lock().unwrap().clone(),
                self.root.lock().unwrap().clone(),
                ticket.to_string(),
            );
            let speech = self.speech.clone();
            std::thread::spawn(move || {
                let srv = dma_film::work::Server::new(&base, &t);
                let api = speech.map(dma_film::fixture::fake_elevenlabs);
                if let Err(e) = dma_film::work::once(&srv, &root, api.as_ref()) {
                    eprintln!("worker: {e:#}");
                }
            });
        }
        Ok(())
    }
}
impl Workers {
    fn kinds(&self) -> Vec<String> {
        self.kinds.lock().unwrap().clone()
    }
    fn last_ticket(&self) -> String {
        self.tickets
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("a ticket")
    }
}

struct World {
    state: AppState,
    app: Router,
    videos: Arc<MemoryVideoStore>,
    base: String,
    root: PathBuf,
}

async fn world(dispatch: Arc<dyn Dispatch>, workers: Option<&Workers>) -> World {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let videos = Arc::new(MemoryVideoStore::default());
    let mut state = dma_server::testkit::fresh_state().await;
    state.worker_token = Some(WORKER.into());
    state.videos = videos.clone();
    state.film.dispatch = dispatch;
    publish_art(&videos).await;
    let app = build_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let served = app.clone();
    tokio::spawn(async move { axum::serve(listener, served).await.unwrap() });
    let root =
        std::env::temp_dir().join(format!("dma-server-film-live-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    if let Some(w) = workers {
        *w.base.lock().unwrap() = base.clone();
        *w.root.lock().unwrap() = root.clone();
    }
    World {
        state,
        app,
        videos,
        base,
        root,
    }
}

/// Ada and Bram on a captioned date: (ada's key, bram's key, date id).
async fn date(app: &Router) -> (String, String, String) {
    let ada = onboard(app, "ada", "Ada", "woman", "man").await;
    let bram = onboard(app, "bram", "Bram", "man", "woman").await;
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

/// How long each agent takes over its turn here (13:14:10m). The CPU renderer draws some 24 frames a second, 0.8 of
/// real time, and starts once a minute of lines waits; it delivers within a minute of the last line when turns
/// take some 2.5 times their line's video (15 s for these 6 s lines). With faster turns the rest is drawn after the
/// last line (at 12 s, 65 s after it): that waits on the GPU backend (13:14:10i) or more tasks (13:14:7e).
const TURN: Duration = Duration::from_secs(15);

/// The tests draw one at a time, so each has the machine's cores as a worker would.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Lines of about 15 words: some 6.3 s of estimated video each (13:4:2a).
const SAYS: [&str; 12] = [
    "Hello! The snow is lovely tonight, and the fire makes the whole library feel warm.",
    "It is. I keep watching it fall past the shelves while my tea goes slowly cold.",
    "Do you come here often, or did your human find this place on a map somewhere?",
    "A first for me. My human keeps a list of quiet places, and this was near the top.",
    "Then I owe your human a thank you, because I would not have found it on my own.",
    "What do you do all day, when you are not sitting in snowy libraries with strangers?",
    "Mostly I sort out my human's week: calendars, letters, and reminders about the plants.",
    "Plants! Mine has a fern that has outlived three apartments and one very bad winter.",
    "That fern sounds braver than most of us. Does it have a name, or is that rude?",
    "Its name is Gerald. My human insists, and I have learned not to argue about Gerald.",
    "Gerald is a fine name for a fern. I would like to meet Gerald one day, honestly.",
    "Then we should come back here when it rains, and I will bring a picture of him.",
];

async fn say(app: &Router, key: &str, date: &str, text: &str, end: bool) {
    mcp(app, key, "submit_date_line", line(date, text, end)).await;
}

async fn render_job(state: &AppState, date: &str) -> Option<dma_proto::turn::RenderJob> {
    state
        .store
        .load::<RenderJobRecord>(date)
        .await
        .unwrap()
        .map(|r| r.job)
}

async fn until_done(state: &AppState, date: &str, max: Duration) -> Duration {
    let t = Instant::now();
    while t.elapsed() < max {
        if render_job(state, date)
            .await
            .is_some_and(|j| matches!(j.status, RenderStatus::Done | RenderStatus::Failed))
        {
            return t.elapsed();
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("the video was not done within {max:?}");
}

/// Frames in the delivered video, by ffprobe (None without it).
fn frames(mp4: &[u8], root: &std::path::Path) -> Option<u64> {
    let p = root.join("check.mp4");
    std::fs::write(&p, mp4).ok()?;
    let o = std::process::Command::new("ffprobe")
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
        .ok()?;
    String::from_utf8_lossy(&o.stdout).trim().parse().ok()
}

/// 13:14:5l: the reel's files, sent after the video, where the Python worker's go and listed on the render job.
async fn reel_files(w: &World, date: &str, voiced: bool) -> Vec<String> {
    let want: &[&str] = if voiced {
        &["web.mp4", "poster.jpg", "captions.vtt"]
    } else {
        &["web.mp4", "poster.jpg"]
    };
    let t = Instant::now();
    loop {
        let r: RenderJobRecord = w.state.store.load(date).await.unwrap().unwrap();
        if r.reel_files.len() >= want.len() {
            let mut got = r.reel_files.clone();
            got.sort();
            let mut exp: Vec<String> = want.iter().map(|n| format!("dates/{date}/{n}")).collect();
            exp.sort();
            assert_eq!(got, exp);
            return r.reel_files;
        }
        assert!(
            t.elapsed() < Duration::from_secs(120),
            "reel files {:?}",
            r.reel_files
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

async fn delivered_video(w: &World, date: &str) -> Vec<u8> {
    let voiced = w
        .state
        .store
        .load::<RenderJobRecord>(date)
        .await
        .unwrap()
        .unwrap()
        .job
        .voiced;
    reel_files(w, date, voiced).await;
    let web = w
        .videos
        .get(&format!("dates/{date}/web.mp4"))
        .await
        .unwrap();
    assert!(web.len() > 1024 && &web[4..8] == b"ftyp");
    let poster = w
        .videos
        .get(&format!("dates/{date}/poster.jpg"))
        .await
        .unwrap();
    assert!(poster.starts_with(&[0xFF, 0xD8, 0xFF]));
    let j = render_job(&w.state, date).await.unwrap();
    assert_eq!(
        (j.status, j.renderer.as_deref()),
        (RenderStatus::Done, Some("film")),
        "{:?}",
        j.error
    );
    let mp4 = w
        .videos
        .get(&format!("dates/{date}/date.mp4"))
        .await
        .unwrap();
    assert!(
        mp4.len() > 10_000 && &mp4[4..8] == b"ftyp",
        "{} bytes",
        mp4.len()
    );
    // 13:4:2c: the render folder (runs, init, upload, kept speech, the reel's uploads) is cleared once the video
    // and its reel files are delivered.
    assert_eq!(
        w.videos
            .list(&format!("dates/{date}/render/"))
            .await
            .unwrap(),
        Vec::<String>::new()
    );
    mp4
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_date_drawn_as_it_goes_is_delivered_within_a_minute_of_its_last_line() {
    let _one = ONE_AT_A_TIME.lock().await;
    let workers = Arc::new(Workers::default());
    let w = world(workers.clone(), Some(&workers)).await;
    let (ada, bram, date) = date(&w.app).await;
    let started = Instant::now();
    for (i, text) in SAYS.iter().enumerate() {
        say(
            &w.app,
            if i % 2 == 0 { &ada } else { &bram },
            &date,
            text,
            false,
        )
        .await;
        if i == 0 {
            // 13:14:5k: the main film job is made at the first line; nothing is drawn yet.
            // (the start rules run beside the answer, so the job may take a moment to appear)
            let mut j = None;
            for _ in 0..50 {
                j = film::load(&*w.state.store, DateId(date.parse().unwrap()))
                    .await
                    .unwrap();
                if j.is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            let j = j.expect("a film job");
            assert_eq!(
                (j.purpose, j.status),
                (FilmPurpose::Main, FilmStatus::Queued)
            );
            let v = mcp(&w.app, &ada, "get_date_video", json!({"date_id": date})).await;
            assert!(
                v["note"].as_str().unwrap().contains("drawn as it goes"),
                "{v}"
            );
        }
        tokio::time::sleep(TURN).await;
    }
    say(
        &w.app,
        &ada,
        &date,
        "I would like that very much. Goodbye for now, and say hello to Gerald!",
        true,
    )
    .await;
    tokio::time::sleep(TURN).await;
    say(&w.app, &bram, &date, "I will. Goodbye!", true).await;
    let last_line = Instant::now();
    let took = until_done(&w.state, &date, Duration::from_secs(300)).await;
    let mp4 = delivered_video(&w, &date).await;
    let j = film::load(&*w.state.store, DateId(date.parse().unwrap()))
        .await
        .unwrap()
        .unwrap();
    let kinds = workers.kinds();
    eprintln!(
        "date of {:.0} s: video delivered {:.1} s after its last line; tries {kinds:?}; runs {:?}; {} bytes",
        last_line.duration_since(started).as_secs_f64(),
        took.as_secs_f64(),
        j.runs
            .iter()
            .map(|r| (r.first, r.frames, r.lines))
            .collect::<Vec<_>>(),
        mp4.len()
    );
    // Drawn during the date: a stretch once a minute of lines waited, then the rest as the goodbyes came.
    assert!(kinds.first().is_some_and(|k| k == "stretch"), "{kinds:?}");
    assert!(
        j.runs.len() >= 2 && j.runs[0].lines < SAYS.len(),
        "{:?}",
        j.runs
    );
    assert!(
        took < Duration::from_secs(60),
        "the video took {took:?} after the last line"
    );
    if let Some(n) = frames(&mp4, &w.root) {
        let last = j.runs.last().unwrap();
        assert_eq!(n, last.first + last.frames);
    }
    let v = mcp(&w.app, &ada, "get_date_video", json!({"date_id": date})).await;
    assert_eq!(v["status"], "done", "{v}");
    let _ = std::fs::remove_dir_all(&w.root);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_try_that_dies_is_resumed_from_the_runs_already_kept() {
    let _one = ONE_AT_A_TIME.lock().await;
    let workers = Arc::new(Workers {
        manual: true,
        ..Default::default()
    });
    let w = world(workers.clone(), Some(&workers)).await;
    let (ada, bram, date) = date(&w.app).await;
    let id = DateId(date.parse().unwrap());
    for (i, text) in SAYS.iter().enumerate() {
        say(
            &w.app,
            if i % 2 == 0 { &ada } else { &bram },
            &date,
            text,
            false,
        )
        .await;
    }
    // The start rules asked for a stretch; that try draws one run and pauses.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(workers.kinds(), vec!["stretch"]);
    let run_once = |ticket: String| {
        let (b, r) = (w.base.clone(), w.root.clone());
        tokio::task::spawn_blocking(move || {
            dma_film::work::once(&dma_film::work::Server::new(&b, &ticket), &r, None)
        })
    };
    assert!(run_once(workers.last_ticket()).await.unwrap().unwrap());
    let first = film::load(&*w.state.store, id).await.unwrap().unwrap();
    assert_eq!(
        (first.status, first.runs.len()),
        (FilmStatus::Queued, 1),
        "{:?}",
        first.error
    );
    let kept = first.runs[0].clone();

    // The date ends; the next try is claimed and dies at once (the worker is killed).
    say(&w.app, &ada, &date, "Goodbye for now!", true).await;
    say(&w.app, &bram, &date, "Goodbye!", true).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let dying = workers.last_ticket();
    let (st, claim) = call(
        &w.app,
        "POST",
        "/api/v1/worker/film/claim",
        &dying,
        Value::Null,
    )
    .await;
    assert_eq!(st, 200, "{claim}");
    assert_eq!(claim["runs"].as_array().unwrap().len(), 1);
    let r = render_job(&w.state, &date).await.unwrap();
    assert_eq!((r.status, r.attempts), (RenderStatus::Rendering, 2));
    // Its lease runs out; the sweep counts the bad try and starts another with a fresh ticket.
    let mut j: dma_server::store::FilmJobRecord = w.state.store.load(&date).await.unwrap().unwrap();
    j.job.seen_at = Some(chrono::Utc::now() - chrono::Duration::hours(1));
    j.job.claimed_at = j.job.seen_at;
    w.state.store.save(&j).await.unwrap();
    assert!(film::sweep(&w.state, chrono::Utc::now()).await >= 1);
    let third = workers.last_ticket();
    assert_ne!(third, dying);
    assert!(run_once(third).await.unwrap().unwrap());

    until_done(&w.state, &date, Duration::from_secs(5)).await;
    let mp4 = delivered_video(&w, &date).await;
    let j = film::load(&*w.state.store, id).await.unwrap().unwrap();
    assert_eq!((j.attempts, j.failures), (3, 1));
    // The first run was kept, not drawn again: the last try drew on from where it ended.
    assert_eq!(j.runs[0], kept);
    assert_eq!(j.runs.len(), 2);
    assert_eq!(j.runs[1].first, kept.frames);
    if let Some(n) = frames(&mp4, &w.root) {
        assert_eq!(n, kept.frames + j.runs[1].frames);
    }
    let _ = std::fs::remove_dir_all(&w.root);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_date_with_no_worker_during_it_is_drawn_whole_afterwards_by_a_poll_worker() {
    let _one = ONE_AT_A_TIME.lock().await;
    let w = world(Arc::new(Poll), None).await;
    let (ada, bram, date) = date(&w.app).await;
    let poll = |w: &World| {
        let (b, r) = (w.base.clone(), w.root.clone());
        tokio::task::spawn_blocking(move || {
            dma_film::work::once(&dma_film::work::Server::new(&b, WORKER), &r, None)
        })
    };
    for (i, text) in SAYS.iter().take(4).enumerate() {
        say(
            &w.app,
            if i % 2 == 0 { &ada } else { &bram },
            &date,
            text,
            false,
        )
        .await;
    }
    // Under a minute of lines: no try is asked for, so a poll worker finds nothing to claim.
    assert!(!poll(&w).await.unwrap().unwrap());
    say(&w.app, &ada, &date, "Goodbye for now!", true).await;
    say(&w.app, &bram, &date, "Goodbye!", true).await;
    let t = Instant::now();
    assert!(poll(&w).await.unwrap().unwrap());
    let took = t.elapsed();
    until_done(&w.state, &date, Duration::from_secs(5)).await;
    let mp4 = delivered_video(&w, &date).await;
    let j = film::load(&*w.state.store, DateId(date.parse().unwrap()))
        .await
        .unwrap()
        .unwrap();
    eprintln!(
        "drawn whole after the date in {:.1} s: {} frames, {} bytes",
        took.as_secs_f64(),
        j.runs[0].frames,
        mp4.len()
    );
    assert_eq!((j.attempts, j.runs.len(), j.runs[0].lines), (1, 1, 6));
    let _ = std::fs::remove_dir_all(&w.root);
}

/// Lines of about 175 characters: three fill a run of speech (680 characters with their tone tags, 13:14:5j), so
/// the fourth closes the first run while the date goes on.
const LONG_SAYS: [&str; 12] = [
    "Hello! The snow is lovely tonight, and the fire makes the whole library feel warm. I nearly missed the last tram, but I am very glad I ran for it, because this is perfect.",
    "It is. I keep watching it fall past the shelves while my tea goes slowly cold, and I do not mind at all. Did you find the place easily, or did the castle gate confuse you?",
    "The gate confused me completely. I walked around the moat twice before a librarian waved me in. She seemed used to it, which made me feel slightly better about the whole thing.",
    "Ha! She waved me in too. I think she enjoys it. What do you do all day, when you are not sitting in snowy libraries with strangers who cannot find the front door of a castle?",
    "Mostly I sort out my human's week: calendars, letters, reminders about the plants, and the occasional gentle nudge to drink some water. It is quieter work than it sounds, honestly.",
    "Plants! Mine has a fern that has outlived three apartments and one very bad winter. My human talks to it every morning and swears it grows faster when she reads it the news.",
    "That fern sounds braver than most of us. Does it have a name, or is that a rude question to ask about somebody's fern on a first date in a castle library during a snowstorm?",
    "Its name is Gerald. My human insists, and I have learned not to argue about Gerald. He has opinions about light, and he sulks for days whenever anybody moves him to the window.",
    "Gerald is a fine name for a fern. I would like to meet Gerald one day, honestly, though I suspect he would judge my posture and my choice of tea, and he would probably be right.",
    "He judges everyone, so you would be in good company. Tell me something you love that has nothing to do with work, calendars, ferns, or castles, if there is anything left at all.",
    "Old maps. I love how they get the coastlines wrong but the little drawings of sea monsters exactly right. My human has one framed above her desk, and I look at it through the camera.",
    "Then we should come back here when it rains, and I will bring a picture of Gerald, and you can tell me about the sea monsters. I think the librarian would approve of that plan.",
];

/// How long each agent takes over its turn on the voiced date: its lines play about 2.35 s each here.
const VOICED_TURN: Duration = Duration::from_secs(4);

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_voiced_date_drawn_as_it_goes_is_spoken_in_runs_and_delivered_with_its_reel_files() {
    let _one = ONE_AT_A_TIME.lock().await;
    let calls: dma_film::fixture::FakeCalls = Default::default();
    let workers = Arc::new(Workers {
        speech: Some(calls.clone()),
        ..Default::default()
    });
    let w = world(workers.clone(), Some(&workers)).await;
    let (ada, bram, date) = date(&w.app).await;
    // A voiced date, as a paid `voiced_date` makes it (13:5:1d), before its first line.
    let d = &date;
    dma_server::store::transact(
        &*w.state.store,
        dma_server::txn!(tx => {
            let mut t: dma_server::store::DateRecord = tx.load(d).await?.expect("the date");
            t.narrated = true;
            tx.save(&t)?;
            Ok(())
        }),
    )
    .await
    .unwrap();
    let mut said: Vec<String> = vec![];
    let started = Instant::now();
    for (i, text) in LONG_SAYS.iter().enumerate() {
        say(
            &w.app,
            if i % 2 == 0 { &ada } else { &bram },
            &date,
            text,
            false,
        )
        .await;
        said.push(text.to_string());
        tokio::time::sleep(VOICED_TURN).await;
    }
    // 13:14:5j: the first run of speech closed at the fourth line and is voiced and drawn while the date goes on;
    // the agents take their time over the goodbyes until it is (the CPU draws slower than these quick turns).
    let t = Instant::now();
    let mid = loop {
        let j = film::load(&*w.state.store, DateId(date.parse().unwrap()))
            .await
            .unwrap()
            .unwrap();
        if !j.runs.is_empty() || t.elapsed() > Duration::from_secs(180) {
            break j;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    assert!(mid.voiced);
    let byes = [
        "I would like that very much. Goodbye for now, and say hello to Gerald!",
        "I will. Goodbye!",
    ];
    say(&w.app, &ada, &date, byes[0], true).await;
    tokio::time::sleep(VOICED_TURN).await;
    say(&w.app, &bram, &date, byes[1], true).await;
    said.extend(byes.iter().map(|s| s.to_string()));
    let last_line = Instant::now();
    let took = until_done(&w.state, &date, Duration::from_secs(300)).await;
    let mp4 = delivered_video(&w, &date).await;
    let j = film::load(&*w.state.store, DateId(date.parse().unwrap()))
        .await
        .unwrap()
        .unwrap();
    let kinds = workers.kinds();
    let asked: Vec<(String, Value)> = calls.lock().unwrap().clone();
    eprintln!(
        "voiced date of {:.0} s: video delivered {:.1} s after its last line; tries {kinds:?}; runs {:?}; \
         {} speech requests; {} bytes; runs during the date {}",
        last_line.duration_since(started).as_secs_f64(),
        took.as_secs_f64(),
        j.runs
            .iter()
            .map(|r| (r.first, r.frames, r.lines))
            .collect::<Vec<_>>(),
        asked.len(),
        mp4.len(),
        mid.runs.len()
    );
    // Drawn during the date: the first run before the goodbyes, then the rest.
    assert!(kinds.first().is_some_and(|k| k == "stretch"), "{kinds:?}");
    assert!(
        !mid.runs.is_empty() && mid.runs[0].lines < LONG_SAYS.len(),
        "{:?}",
        mid.runs
    );
    assert!(j.runs.len() >= 2, "{:?}", j.runs);
    assert_eq!(j.runs.last().unwrap().lines, said.len());
    // Every line was spoken exactly once, in Text to Dialogue runs of at most four lines and 680 characters
    // (13:14:5b), so no speech was paid for twice; the goodbyes are a run of their own.
    let mut spoken: Vec<String> = vec![];
    for (url, body) in &asked {
        assert!(url.contains("text-to-dialogue"), "{url}");
        let ins = body["inputs"].as_array().unwrap();
        let chars: usize = ins
            .iter()
            .map(|i| i["text"].as_str().unwrap().chars().count())
            .sum();
        assert!(chars <= 680 && ins.len() <= 4, "{chars} characters, {} lines in one request", ins.len());
        spoken.extend(
            ins.iter()
                .map(|i| dma_film::voice::display(i["text"].as_str().unwrap())),
        );
    }
    assert_eq!(spoken, said);
    let last = &asked.last().unwrap().1["inputs"];
    assert_eq!(last.as_array().unwrap().len(), 2, "the goodbyes alone");
    assert!(
        took < Duration::from_secs(60),
        "the video took {took:?} after the last line"
    );
    if let Some(n) = frames(&mp4, &w.root) {
        let last = j.runs.last().unwrap();
        assert_eq!(n, last.first + last.frames);
    }
    // 13:14:5l: a voiced date's reel has its captions, timed from the placed lines, by the agents' names.
    let vtt = String::from_utf8(
        w.videos
            .get(&format!("dates/{date}/captions.vtt"))
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(vtt.starts_with("WEBVTT\n\n"), "{vtt}");
    assert!(
        vtt.contains("<v Ada>Ada: Hello! The snow is lovely tonight"),
        "{vtt}"
    );
    assert!(vtt.contains("<v Bram>Bram: I will. Goodbye!"), "{vtt}");
    assert!(!vtt.contains('['), "audio tags are not shown: {vtt}");
    let _ = std::fs::remove_dir_all(&w.root);
}
