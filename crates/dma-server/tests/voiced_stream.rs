// Implements 13:15:3b, 13:15:6d, 13:15:6g, 13:15:6i, 13:15:6j — a paid, voiced, live-streamed date end to end: the
// film worker runs in process for each ticket against the server on a socket, its speech from a fake ElevenLabs;
// on the Firestore emulator when FIRESTORE_EMULATOR_HOST is set (deploy/firestore-emulator.sh --test
// voiced_stream), else in memory. Each line is voiced once, a line or an exchange at a time, and reaches the stream
// with its speech soon after it is written; the fragments carry the speech over the song at the times the lines
// were placed; and the delivered video is the streamed fragments joined, packet for packet.
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::Request;
use dma_domain::DateId;
use dma_proto::film::FilmStatus;
use dma_server::film::{self, Dispatch};
use dma_server::render_queue::{MemoryVideoStore, VideoStore};
use dma_server::store::{DateRecord, StoreExt, StreamRecord};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tower::ServiceExt;

mod film_kit;
use film_kit::*;

/// Starts a film worker in process for each ticket, speaking through a fake ElevenLabs that records each request.
#[derive(Default)]
struct Workers {
    base: Mutex<String>,
    root: Mutex<PathBuf>,
    kinds: Mutex<Vec<String>>,
    calls: dma_film::fixture::FakeCalls,
}
#[async_trait::async_trait]
impl Dispatch for Workers {
    async fn start(&self, kind: &str, _id: DateId, ticket: &str) -> dma_server::Result<()> {
        self.kinds.lock().unwrap().push(kind.to_string());
        let (base, root, t, calls) = (
            self.base.lock().unwrap().clone(),
            self.root.lock().unwrap().clone(),
            ticket.to_string(),
            self.calls.clone(),
        );
        std::thread::spawn(move || {
            let srv = dma_film::work::Server::new(&base, &t);
            let api = dma_film::fixture::fake_elevenlabs(calls);
            if let Err(e) = dma_film::work::once(&srv, &root, Some(&api)) {
                eprintln!("worker: {e:#}");
            }
        });
        Ok(())
    }
}

async fn get(app: &Router, path: &str) -> (u16, Vec<u8>) {
    let res = app
        .clone()
        .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let st = res.status().as_u16();
    (
        st,
        to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
}

async fn get_json(app: &Router, path: &str) -> Value {
    serde_json::from_slice(&get(app, path).await.1).unwrap_or(Value::Null)
}

/// Each packet of a file: (kind, pts, size, MD5 of its bytes), video then sound.
fn packets(p: &Path) -> Vec<(String, String, String, String)> {
    let o = Command::new("ffprobe")
        .args(["-v", "error", "-show_data_hash", "MD5", "-show_entries"])
        .args(["packet=codec_type,pts,size,data_hash", "-of", "csv=p=0"])
        .arg(p)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let mut out: Vec<(String, String, String, String)> = String::from_utf8_lossy(&o.stdout)
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(',').collect();
            (f.len() >= 4).then(|| (f[0].into(), f[1].into(), f[2].into(), f[3].into()))
        })
        .collect();
    out.sort_by(|a, b| {
        (a.0.as_str(), a.1.parse::<i64>().unwrap_or(0))
            .cmp(&(b.0.as_str(), b.1.parse::<i64>().unwrap_or(0)))
    });
    out
}

/// The file's sound as mono samples at 48 kHz.
fn sound(p: &Path) -> Vec<f32> {
    let o = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(p)
        .args([
            "-map", "0:a", "-f", "s16le", "-ac", "1", "-ar", "48000", "-",
        ])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    o.stdout
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| i16::from_le_bytes(*c) as f32 / 32768.0)
        .collect()
}

/// Where the fake voices' tones sound: (start, end) s of each stretch louder than any song, at least 1 s long.
fn speech_spans(x: &[f32]) -> Vec<(f64, f64)> {
    let w = 960; // 20 ms
    let loud: Vec<bool> = x
        .chunks(w)
        .map(|c| (c.iter().map(|v| v * v).sum::<f32>() / c.len() as f32).sqrt() > 0.12)
        .collect();
    let mut out = vec![];
    let mut i = 0;
    while i < loud.len() {
        if loud[i] {
            let a = i;
            while i < loud.len() && loud[i] {
                i += 1;
            }
            if i - a >= 50 {
                out.push((a as f64 * 0.02, i as f64 * 0.02));
            }
        }
        i += 1;
    }
    out
}

/// A quiet song of 8 s, as mp3.
fn song(dir: &Path) -> Vec<u8> {
    let p = dir.join("song.mp3");
    let st = Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i"])
        .arg("sine=frequency=523:sample_rate=44100:duration=8")
        .args(["-af", "volume=0.5", "-c:a", "libmp3lame", "-b:a", "128k"])
        .arg(&p)
        .status()
        .unwrap();
    assert!(st.success());
    std::fs::read(p).unwrap()
}

const SAYS: [&str; 8] = [
    "Hello! The snow is lovely tonight, and the fire is warm.",
    "It is. I keep watching it fall past the shelves.",
    "Do you come here often?",
    "A first for me. My human keeps a list of quiet places.",
    "Then I owe your human a thank you.",
    "What do you do all day?",
    "Mostly I sort out my human's week, and the plants.",
    "Plants! Mine has a fern called Gerald.",
];

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_voiced_streamed_date_is_heard_as_it_goes_and_delivered_as_its_stream_joined() {
    if Command::new("ffprobe").arg("-version").output().is_err() {
        eprintln!("skipped: no ffmpeg");
        return;
    }
    let workers = Arc::new(Workers::default());
    let videos = Arc::new(MemoryVideoStore::default());
    let mut state = dma_server::testkit::fresh_state().await;
    state.worker_token = Some(WORKER.into());
    state.videos = videos.clone();
    state.film.dispatch = workers.clone();
    publish_art(&videos).await;
    let root =
        std::env::temp_dir().join(format!("dma-server-voiced-stream-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    videos
        .put(
            "art/music/library.json",
            br#"[{"file":"t.mp3","style":"jazz"}]"#,
        )
        .await
        .unwrap();
    videos.put("art/music/t.mp3", &song(&root)).await.unwrap();
    let app = build_app(&state, &workers, &root).await;

    let ada = onboard(&app, "ada", "Ada", "woman", "man").await;
    let bram = onboard(&app, "bram", "Bram", "man", "woman").await;
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let req = mcp(&app, &ada, "request_date", json!({"target_username":"bram","proposed_setting_id":setting,"opening_note":"Coffee?","record_video_requested":true,"schedule_proposal":{"kind":"immediate"},"voiced":true,"live_stream":true})).await;
    let acc = mcp(
        &app,
        &bram,
        "respond_date_request",
        json!({"date_request_id":req["id"],"action":"accept","voiced":true,"live_stream":true}),
    )
    .await;
    let date = acc["date_id"].as_str().unwrap().to_string();
    let id = DateId(date.parse().unwrap());
    // Voices and the stream paid (as the webhook's confirm makes them), before the first line.
    let mut t: DateRecord = state.store.load(&date).await.unwrap().unwrap();
    t.narrated = true;
    t.stream = Some(StreamRecord::new(t.date.agents[0]));
    state.store.save(&t).await.unwrap();
    let v = mcp(&app, &ada, "get_date_turn", json!({"date_id": date})).await;
    let url = v["extras"]["live_stream"]["watch_url"]
        .as_str()
        .expect("a watch link")
        .to_string();
    let a = format!("/api/v1/watch/{}", url.rsplit('/').next().unwrap());

    // The date: each line is in the stream, drawn with its speech, soon after it is written (13:15:6g, 13:15:6j).
    // Lines 3 and 4 come at once while line 2 is being voiced and drawn, so they are voiced together.
    let mut said: Vec<String> = vec![];
    let mut heard = vec![];
    for (i, text) in SAYS.iter().enumerate() {
        let who = if i % 2 == 0 { &ada } else { &bram };
        let written = Instant::now();
        mcp(&app, who, "submit_date_line", line(&date, text, false)).await;
        said.push(text.to_string());
        if i == 2 || i == 3 {
            continue;
        }
        loop {
            let s = get_json(&app, &format!("{a}/status?after=0")).await;
            if s["drawn_lines"].as_u64().unwrap_or(0) as usize > i {
                break;
            }
            assert!(
                written.elapsed() < Duration::from_secs(240),
                "line {i} not streamed: {s}"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        heard.push(written.elapsed().as_secs_f64());
        // the other agent thinks a little
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let byes = ["Goodbye for now, and thank you!", "Goodbye!"];
    mcp(&app, &ada, "submit_date_line", line(&date, byes[0], true)).await;
    mcp(&app, &bram, "submit_date_line", line(&date, byes[1], true)).await;
    said.extend(byes.iter().map(|s| s.to_string()));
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
    let delivered = t0.elapsed().as_secs_f64();

    // Each line voiced exactly once, alone or with its reply, in order: nothing paid for twice.
    let asked = workers.calls.lock().unwrap().clone();
    let mut spoken = vec![];
    let mut pairs = 0;
    for (url, body) in &asked {
        let texts: Vec<String> = if url.contains("text-to-dialogue") {
            pairs += 1;
            body["inputs"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| i["text"].as_str().unwrap().to_string())
                .collect()
        } else {
            vec![body["text"].as_str().unwrap().to_string()]
        };
        assert!(texts.len() <= 2, "{} lines in one request", texts.len());
        spoken.extend(texts.iter().map(|t| dma_film::voice::display(t)));
    }
    assert_eq!(spoken, said, "every line voiced once, in order");
    assert!(
        pairs >= 1,
        "lines in hand together are voiced as an exchange"
    );

    // The stream at the same link, joined: init and every fragment.
    let (_, pl) = get(&app, &format!("{a}/live.m3u8")).await;
    let pl = String::from_utf8(pl).unwrap();
    assert!(pl.trim_end().ends_with("#EXT-X-ENDLIST"), "{pl}");
    let map = pl
        .lines()
        .find_map(|l| l.strip_prefix("#EXT-X-MAP:URI=\""))
        .unwrap()
        .trim_end_matches('"');
    let (st, mut joined) = get(&app, &format!("{a}/{map}")).await;
    assert_eq!(st, 200);
    assert!(
        joined.windows(4).any(|w| w == b"mp4a"),
        "the init has a sound track"
    );
    for seg in pl.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        let (st, bytes) = get(&app, &format!("{a}/{seg}")).await;
        assert!(st == 200 && bytes.len() < 2_000_000, "{seg}: {st}");
        joined.extend(bytes);
    }
    let streamed = root.join("streamed.mp4");
    std::fs::write(&streamed, &joined).unwrap();
    let final_mp4 = root.join("date.mp4");
    std::fs::write(
        &final_mp4,
        videos.get(&format!("dates/{date}/date.mp4")).await.unwrap(),
    )
    .unwrap();

    // The delivered video is the stream joined: the same packets, video and sound, byte for byte.
    let (s, f) = (packets(&streamed), packets(&final_mp4));
    let kinds =
        |v: &[(String, String, String, String)], k: &str| v.iter().filter(|p| p.0 == k).count();
    assert!(
        kinds(&s, "video") > 300 && kinds(&s, "audio") > 300,
        "{} packets",
        s.len()
    );
    assert_eq!(s.len(), f.len(), "packets streamed and delivered");
    assert!(s == f, "the delivered video is not the stream joined");

    // The speech is in the fragments where the lines were placed (the reel's captions are timed from the plan),
    // over the song, which plays between the lines.
    let x = sound(&streamed);
    let spans = speech_spans(&x);
    let t1 = Instant::now();
    let vtt = loop {
        // the reel's files follow the video (13:14:5l)
        if let Ok(b) = videos.get(&format!("dates/{date}/captions.vtt")).await {
            break String::from_utf8(b).unwrap();
        }
        assert!(t1.elapsed() < Duration::from_secs(180), "no captions");
        tokio::time::sleep(Duration::from_millis(300)).await;
    };
    let secs = |t: &str| -> f64 {
        let p: Vec<f64> = t.trim().split(':').map(|v| v.parse().unwrap()).collect();
        p[0] * 3600.0 + p[1] * 60.0 + p[2]
    };
    let cues: Vec<f64> = vtt
        .lines()
        .filter_map(|l| l.split_once(" --> ").map(|(a, _)| secs(a)))
        .collect();
    assert_eq!(spans.len(), said.len(), "speech heard {spans:?}");
    for (k, (s0, s1)) in spans.iter().enumerate() {
        assert!(
            cues.iter().any(|c| (c - s0).abs() < 0.3),
            "line {k}'s speech at {s0:.2} s matches no caption {cues:?}"
        );
        assert!(
            (1.2..2.0).contains(&(s1 - s0)),
            "line {k}'s speech lasts {:.2} s",
            s1 - s0
        );
    }
    let mut between: Vec<f32> = x
        .chunks(960)
        .enumerate()
        .filter(|(k, _)| {
            let t = *k as f64 * 0.02;
            t > 2.0
                && t < spans.last().unwrap().0
                && !spans.iter().any(|s| t > s.0 - 0.3 && t < s.1 + 0.3)
        })
        .map(|(_, c)| (c.iter().map(|v| v * v).sum::<f32>() / c.len() as f32).sqrt())
        .collect();
    between.sort_by(f32::total_cmp);
    let song_level = between[between.len() / 2];
    assert!(
        song_level > 0.015 && song_level < 0.1,
        "the song between lines: {song_level}"
    );

    eprintln!(
        "voiced stream: {} lines, {} requests ({pairs} dialogue pairs); line written to its speech streamed: {:?} s \
         (median {:.1}); delivered {delivered:.1} s after the last line; tries {:?}",
        said.len(),
        asked.len(),
        heard
            .iter()
            .map(|h| (h * 10.0).round() / 10.0)
            .collect::<Vec<_>>(),
        {
            let mut h = heard.clone();
            h.sort_by(f64::total_cmp);
            h[h.len() / 2]
        },
        workers.kinds.lock().unwrap()
    );
    let _ = std::fs::remove_dir_all(&root);
}

async fn build_app(state: &dma_server::AppState, workers: &Workers, root: &Path) -> Router {
    let app = dma_server::build_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    *workers.base.lock().unwrap() = format!("http://{}", listener.local_addr().unwrap());
    *workers.root.lock().unwrap() = root.to_path_buf();
    let served = app.clone();
    tokio::spawn(async move { axum::serve(listener, served).await.unwrap() });
    app
}
