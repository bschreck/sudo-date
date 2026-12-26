//! Implements 14:2:1x, 13:14:7k, 13:14:7h, 13:14:7p, 13:14:7i, 13:14:8h, 13:14:5b, 13:14:5e, 13:4:2e, 13:14:5i, 13:14:5j, 13:14:5k,
//! 13:14:5l, 13:14:5m, 13:15:6g, 13:15:6i, 13:15:6j, 13:15:6k: `dma-film work`, the film worker. It claims a film job from the server (with a ticket, or with the
//! worker token as a `poll` worker), fetches the art, the song and the kept speech by the links the claim carries,
//! voices what is not yet voiced (each paid response kept at once through an upload session), draws the whole date,
//! sends the video to the bucket through its upload session and calls `finished`, then makes and sends the reel's
//! files (13:14:5l). It holds no bucket credentials; the only secret it may use is the ElevenLabs key, and a date
//! whose speech is all kept needs none.

use crate::atlas::{Character, Scene};
use crate::caption::{Captioner, font_path};
use crate::date::DateDir;
use crate::draw::{Backend, Cpu};
use crate::plan::Line;
use crate::sound::Mix;
use crate::voice::{self, ElevenLabs, SpeechStore, Turn, Voicer};
use anyhow::{Context, Result, anyhow, bail};
use dma_proto::film::{
    FilmFile, FilmLines, FilmPurpose, FilmRun, FilmWork, LEGACY_RUN, SPEECH_RUN, closed_lines, speech_runs,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// A piece of an upload: a multiple of 256 KiB, as resumable uploads require (13:4:2e).
pub const UPLOAD_PIECE: u64 = 16 * 1024 * 1024;
pub const UPLOAD_TRIES: u32 = 6;
/// How often progress is reported while drawing; each report renews the claim (13:4:2d).
pub const REPORT_EVERY: Duration = Duration::from_secs(30);

/// The claim is no longer this worker's (409): another try reports the outcome.
#[derive(Debug)]
pub struct Superseded;
impl std::fmt::Display for Superseded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the claim was taken over")
    }
}
impl std::error::Error for Superseded {}

/// The job's date was erased (410, 13:14:7i): there is nothing left to draw for or report to.
#[derive(Debug)]
pub struct Gone;
impl std::fmt::Display for Gone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the date was erased")
    }
}
impl std::error::Error for Gone {}

/// The answers that stop a try quietly (13:14:7i): 409, the claim is no longer this worker's; 410, the date is gone.
pub fn stop_for(status: u16) -> Option<anyhow::Error> {
    match status {
        409 => Some(Superseded.into()),
        410 => Some(Gone.into()),
        _ => None,
    }
}

/// The server, as the worker sees it.
pub struct Server {
    base: String,
    bearer: String,
    http: ureq::Agent,
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .build()
        .into()
}

impl Server {
    /// `base` is `DMA_SERVER_URL`; `bearer` a ticket or the worker token.
    pub fn new(base: &str, bearer: &str) -> Server {
        Server {
            base: base.trim_end_matches('/').to_string(),
            bearer: bearer.to_string(),
            http: agent(Duration::from_secs(600)),
        }
    }

    /// A link as the claim gives it: a path on this server, or a whole URL (a bucket's upload session).
    pub fn url(&self, link: &str) -> String {
        if link.starts_with('/') {
            format!("{}{link}", self.base)
        } else {
            link.to_string()
        }
    }

    fn post(&self, path: &str, body: &Value) -> Result<(u16, Value)> {
        let mut r = self
            .http
            .post(&self.url(path))
            .header("authorization", &format!("Bearer {}", self.bearer))
            .header("content-type", "application/json")
            .send(&serde_json::to_vec(body)?[..])
            .with_context(|| format!("the server did not answer {path}"))?;
        let st = r.status().as_u16();
        let text = r.body_mut().read_to_string().unwrap_or_default();
        Ok((
            st,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        ))
    }

    fn call(&self, path: &str, body: &Value) -> Result<Value> {
        let (st, v) = self.post(path, body)?;
        if let Some(stop) = stop_for(st) {
            return Err(stop);
        }
        match st {
            200..=299 => Ok(v),
            _ => bail!(
                "{path} answered {st}: {}",
                v["error"].as_str().unwrap_or(&v.to_string())
            ),
        }
    }

    /// `POST /api/v1/worker/film/claim`: a try to draw, or none waiting (204).
    pub fn claim(&self) -> Result<Option<FilmWork>> {
        let (st, v) = self.post("/api/v1/worker/film/claim", &json!({}))?;
        match st {
            204 => Ok(None),
            200 => Ok(Some(
                serde_json::from_value(v).context("the claim is not a film job")?,
            )),
            _ => bail!(
                "the claim answered {st}: {}",
                v["error"].as_str().unwrap_or(&v.to_string())
            ),
        }
    }

    fn job(&self, w: &FilmWork, what: &str) -> String {
        format!(
            "/api/v1/worker/film/{}/{what}?attempt={}",
            w.date_id, w.attempt
        )
    }

    /// Reports progress, which renews the claim; a 409 stops the try, other errors are only logged.
    pub fn progress(
        &self,
        w: &FilmWork,
        stage: &str,
        done: u64,
        total: u64,
        left: Option<f64>,
    ) -> Result<()> {
        let body = json!({"stage": stage, "frames_done": done, "frames_total": total,
            "seconds_left": left.map(|s| s.round().max(0.0) as u64)});
        match self.post(&self.job(w, "progress"), &body) {
            Ok((st, _)) => match stop_for(st) {
                Some(stop) => Err(stop),
                None if st >= 400 => {
                    eprintln!("  progress answered {st}");
                    Ok(())
                }
                None => Ok(()),
            },
            Err(e) => {
                eprintln!("  could not report progress: {e}");
                Ok(())
            }
        }
    }

    /// One of the try's files to the bucket through its upload session (13:4:2e, 13:14:7i).
    pub fn upload(&self, w: &FilmWork, name: &str, path: &Path) -> Result<()> {
        let size = std::fs::metadata(path)?.len();
        let s = self.call(&self.job(w, "upload"), &json!({"name": name, "size": size}))?;
        let url = s["upload_url"]
            .as_str()
            .ok_or_else(|| anyhow!("no upload session for {name}"))?;
        put_resumable(&self.url(url), path, size, UPLOAD_PIECE, UPLOAD_TRIES)
    }

    /// 13:14:5i: a run uploaded is reported, and kept by the server.
    pub fn runs(&self, w: &FilmWork, r: &FilmRun) -> Result<Value> {
        self.call(&self.job(w, "runs"), &serde_json::to_value(r)?)
    }

    /// 13:14:5k: the date's lines once there are more than `have` or it has ended (else after 50 s).
    pub fn lines_wait(&self, w: &FilmWork, have: usize, wait: u64) -> Result<FilmLines> {
        let path = format!("{}&have={have}&wait={wait}", self.job(w, "lines/wait"));
        Ok(serde_json::from_value(self.call(&path, &json!({}))?)?)
    }

    /// 13:14:5k: this try drew what it could; the job waits for the start rules again.
    pub fn pause(&self, w: &FilmWork) -> Result<Value> {
        self.call(&self.job(w, "pause"), &json!({}))
    }

    pub fn finished(&self, w: &FilmWork, size: u64) -> Result<Value> {
        self.call(&self.job(w, "finished"), &json!({"size": size}))
    }

    /// 13:14:5l: one of the reel's files, after the video was delivered, through its own upload session.
    pub fn reel(&self, w: &FilmWork, path: &Path) -> Result<()> {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let size = std::fs::metadata(path)?.len();
        let body = json!({"name": name, "size": size});
        let s = self.call(&self.job(w, "reel"), &body)?;
        let url = s["upload_url"]
            .as_str()
            .ok_or_else(|| anyhow!("no upload session for {name}"))?;
        put_resumable(&self.url(url), path, size, UPLOAD_PIECE, UPLOAD_TRIES)?;
        self.call(&self.job(w, "reel/finished"), &body)?;
        Ok(())
    }

    /// Reports a failed try; a transport error or a superseded claim is only logged.
    pub fn fail(&self, w: &FilmWork, error: &str) {
        let e: String = error.chars().take(500).collect();
        if let Err(x) = self.post(&self.job(w, "fail"), &json!({"error": e})) {
            eprintln!("  could not report the failure: {x}");
        }
    }

    /// A link's bytes into `dest`.
    pub fn fetch(&self, link: &str, dest: &Path) -> Result<u64> {
        let mut r = self
            .http
            .get(&self.url(link))
            .call()
            .with_context(|| format!("could not fetch {}", dest.display()))?;
        if r.status().as_u16() != 200 {
            bail!("fetching {} answered {}", dest.display(), r.status());
        }
        let mut f = std::fs::File::create(dest)?;
        let n = std::io::copy(&mut r.body_mut().as_reader(), &mut f)?;
        Ok(n)
    }
}

/// 13:4:2e: `path` to a resumable upload session in pieces; after an error the session is asked where it stands
/// (`bytes */size`) and the upload goes on from there, up to `tries` errors with backoff. The session URL is the
/// only credential: nothing else is sent to it.
pub fn put_resumable(url: &str, path: &Path, size: u64, piece: u64, tries: u32) -> Result<()> {
    // A session answers a piece short of the end with 308 and no Location: "go on", not a redirect (13:14:7n).
    let http: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(300)))
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .build()
        .into();
    let mut f = std::fs::File::open(path)?;
    let (mut offset, mut errors) = (0u64, 0u32);
    let resume_at = |r: &ureq::http::Response<ureq::Body>| -> u64 {
        r.headers()
            .get("range")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("bytes=0-"))
            .and_then(|v| v.parse::<u64>().ok())
            .map_or(0, |e| e + 1)
    };
    loop {
        let sent = if offset >= size {
            http.put(url)
                .header("content-range", &format!("bytes */{size}"))
                .send(&[][..])
        } else {
            let n = piece.min(size - offset);
            let mut buf = vec![0u8; n as usize];
            f.seek(SeekFrom::Start(offset))?;
            f.read_exact(&mut buf)?;
            http.put(url)
                .header(
                    "content-range",
                    &format!("bytes {offset}-{}/{size}", offset + n - 1),
                )
                .send(&buf[..])
        };
        let err = match sent {
            Ok(r) => match r.status().as_u16() {
                200 | 201 => return Ok(()),
                308 => {
                    offset = resume_at(&r);
                    continue;
                }
                st if st < 500 && st != 408 && st != 429 => {
                    bail!(
                        "the bucket refused the upload of {}: HTTP {st}",
                        path.display()
                    )
                }
                st => format!("HTTP {st}"),
            },
            Err(e) => e.to_string(),
        };
        errors += 1;
        if errors >= tries {
            bail!(
                "the upload of {} failed {errors} times; last: {err}",
                path.display()
            );
        }
        eprintln!("  upload interrupted at {offset} of {size} bytes ({err}); resuming");
        std::thread::sleep(Duration::from_secs(2u64.pow(errors).min(60)));
        if let Ok(q) = http
            .put(url)
            .header("content-range", &format!("bytes */{size}"))
            .send(&[][..])
        {
            match q.status().as_u16() {
                200 | 201 => return Ok(()),
                308 => offset = resume_at(&q),
                _ => {}
            }
        }
    }
}

/// The speech a date already has: responses kept in the bucket, found by name, and each new one uploaded the
/// moment it is paid for (13:14:1h, 13:14:7i).
pub struct Kept<'a> {
    pub have: HashMap<String, Value>,
    pub server: Option<(&'a Server, &'a FilmWork)>,
    pub dir: PathBuf,
}

impl SpeechStore for Kept<'_> {
    fn get(&mut self, name: &str) -> Option<Value> {
        self.have.get(name).cloned()
    }
    fn put(&mut self, name: &str, v: &Value) -> Result<()> {
        if let Some((srv, w)) = self.server {
            let p = self.dir.join(name);
            std::fs::write(&p, serde_json::to_vec(v)?)?;
            srv.upload(w, &format!("speech/{name}"), &p)?;
            let _ = std::fs::remove_file(&p);
        }
        self.have.insert(name.to_string(), v.clone());
        Ok(())
    }
}

/// The turns as the voice module takes them.
pub fn turns(w: &FilmWork) -> Vec<Turn> {
    w.lines
        .iter()
        .map(|l| Turn {
            say: l.say.clone(),
            tone: l.tone.clone(),
            action: if l.action.is_empty() {
                "none".into()
            } else {
                l.action.clone()
            },
            slot: l.slot,
        })
        .collect()
}

/// Every line of the date ready to draw: a captioned line its estimated length (13:4:2a); a voiced date's lines in
/// the runs of 13:14:5b, each from its kept response, else voiced now.
pub fn prepare(
    w: &FilmWork,
    api: Option<&ElevenLabs>,
    kept: &mut Kept,
    log: &mut dyn FnMut(&str),
) -> Result<Vec<Line>> {
    let turns = turns(w);
    if !w.voiced {
        return Ok(turns
            .iter()
            .enumerate()
            .map(|(i, t)| voice::captioned_line(t, i))
            .collect());
    }
    let groups = speech_groups(w, w.lines.len());
    prepare_groups(w, &groups, api, kept, log)
}

/// The voiced lengths of a voiced date's lines (13:14:5j).
pub fn voiced_sizes(w: &FilmWork) -> Vec<usize> {
    turns(w)
        .iter()
        .map(|t| voice::voiced(t).chars().count())
        .collect()
}

/// 13:14:5j: the runs of speech of the first `n` lines (cut at the goodbyes), as line numbers.
pub fn speech_groups(w: &FilmWork, n: usize) -> Vec<Vec<usize>> {
    speech_runs(&voiced_sizes(w), w.goodbye_from, SPEECH_RUN)
        .into_iter()
        .filter(|r| r.end <= n)
        .map(|r| r.collect())
        .collect()
}

/// 13:15:6d, 13:15:6g: a streamed voiced date's lines `from..to` in the groups they are voiced in, a line or an
/// exchange at a time and never waiting for a reply. Speech already kept decides first, so every try finds the same
/// groups and nothing is paid for twice: a stretch kept as it is (a run of 13:14:5j voiced before the stream was
/// bought, a pair, or a line alone), else a line and the next together when the next is in hand, said by the other
/// seat and has no speech of its own kept, else the line alone.
pub fn stream_groups(w: &FilmWork, from: usize, to: usize, kept: &Kept) -> Vec<Vec<usize>> {
    let turns = turns(w);
    let voices = voice::voices_of(&w.voices);
    let to = to.min(turns.len());
    let input = |i: usize| (voice::voiced(&turns[i]), voices[turns[i].slot].clone());
    let has_dlg = |r: std::ops::Range<usize>| {
        r.len() > 1
            && r.end <= to
            && kept
                .have
                .contains_key(&voice::dialogue_name(&r.map(input).collect::<Vec<_>>()))
    };
    let has_tts = |i: usize| {
        kept.have
            .contains_key(&voice::speak_name(&input(i).0, &input(i).1))
    };
    // 13:15:6g: a run voiced before the stream was bought, under today's cut or the one before 2026-12-10
    let sizes = voiced_sizes(w);
    let runs: Vec<_> = [SPEECH_RUN, LEGACY_RUN]
        .into_iter()
        .flat_map(|c| speech_runs(&sizes, w.goodbye_from, c))
        .collect();
    let kept_at = |i: usize| -> Option<std::ops::Range<usize>> {
        runs.iter()
            .find(|r| r.start == i && has_dlg((*r).clone()))
            .cloned()
            .or_else(|| has_dlg(i..i + 2).then_some(i..i + 2))
            .or_else(|| has_tts(i).then_some(i..i + 1))
    };
    let mut out = vec![];
    let mut i = from;
    while i < to {
        let g = kept_at(i).unwrap_or_else(|| {
            let pair = i + 1 < to && turns[i + 1].slot != turns[i].slot && kept_at(i + 1).is_none();
            i..if pair { i + 2 } else { i + 1 }
        });
        i = g.end;
        out.push(g.collect());
    }
    out
}

/// The voiced lines of `groups`, each group one run of speech: from its kept response, else voiced now.
pub fn prepare_groups(
    w: &FilmWork,
    groups: &[Vec<usize>],
    api: Option<&ElevenLabs>,
    kept: &mut Kept,
    log: &mut dyn FnMut(&str),
) -> Result<Vec<Line>> {
    let turns = turns(w);
    let mut vc = Voicer::new(api, kept, w.voices.clone());
    let mut out = vec![];
    for g in groups.iter().cloned() {
        let lines = vc.voice(&turns, &g)?;
        for m in vc.log.drain(..) {
            log(&format!("  {m}"));
        }
        out.extend(lines);
    }
    Ok(out)
}

/// What one try measured.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Done {
    pub date_id: String,
    pub attempt: u32,
    pub fetch_s: f64,
    pub speech_s: f64,
    pub load_s: f64,
    pub render: crate::render::Report,
    pub upload_s: f64,
    /// Making and sending the reel's files, after the video was delivered (13:14:5l).
    pub reel_s: f64,
    pub total_s: f64,
    pub bytes: u64,
}

/// How long a `stay` try waits for more lines before it pauses (13:14:5k).
pub const STAY_FOR: Duration = Duration::from_secs(600);

/// A run this try knows: kept by the server (its link) or drawn here (its file).
struct Held {
    run: FilmRun,
    url: Option<String>,
    file: Option<PathBuf>,
}

/// What a try of the main job did (13:14:5k): delivered the video, or drew what it could and paused.
#[derive(Debug, Clone, serde::Serialize)]
pub enum Live {
    Delivered(Done),
    Paused { runs: usize, frames: u64 },
}

/// 13:15:6k: what the try and its voicer share. The try hands over the date's lines as it last saw them; the
/// voicer hands back each group of lines as soon as it is voiced.
#[derive(Default)]
struct Voicing {
    w: Option<FilmWork>,
    /// Bumped whenever `w` changes; `busy` is set with it and cleared by the voicer once it has voiced every group
    /// that `w` makes ready.
    version: u64,
    busy: bool,
    /// Voiced lines not yet taken by the try, in order, and how many of the date's lines are voiced.
    fresh: Vec<Line>,
    upto: usize,
    error: Option<anyhow::Error>,
    stop: bool,
}

type Shared = (std::sync::Mutex<Voicing>, std::sync::Condvar);

/// The lines of a voiced date ready to voice now: all of a stream's, else those in closed runs (13:14:5j).
fn voice_ready(w: &FilmWork) -> usize {
    if w.stream {
        w.lines.len()
    } else {
        closed_lines(&voiced_sizes(w), w.goodbye_from, w.ended, SPEECH_RUN)
    }
}

/// 13:15:6k: the voicer thread. Voices the groups of 13:15:6g (or the closed runs of 13:14:5j) from the first line
/// not yet voiced, one at a time, handing each back as soon as it is voiced.
fn voicer(shared: &Shared, api: Option<&ElevenLabs>, mut kept: Kept) {
    let (m, cv) = shared;
    let mut seen = 0;
    let mut upto = 0;
    loop {
        let w = {
            let mut g = m.lock().unwrap();
            loop {
                if g.stop {
                    return;
                }
                if g.version != seen {
                    break;
                }
                g.busy = false;
                cv.notify_all();
                g = cv.wait(g).unwrap();
            }
            seen = g.version;
            g.w.clone().expect("lines handed over")
        };
        let ready = voice_ready(&w);
        let groups: Vec<Vec<usize>> = if w.stream {
            stream_groups(&w, upto, ready, &kept)
        } else {
            speech_groups(&w, ready)
                .into_iter()
                .filter(|g| g[0] >= upto)
                .collect()
        };
        for grp in groups {
            if m.lock().unwrap().stop {
                return;
            }
            let end = grp[grp.len() - 1] + 1;
            let r = prepare_groups(
                &w,
                std::slice::from_ref(&grp),
                api,
                &mut kept,
                &mut |l| eprintln!("{l}"),
            );
            let mut g = m.lock().unwrap();
            match r {
                Ok(lines) => {
                    g.fresh.extend(lines);
                    upto = end;
                    g.upto = upto;
                    cv.notify_all();
                }
                Err(e) => {
                    g.error = Some(e);
                    g.busy = false;
                    cv.notify_all();
                    return;
                }
            }
        }
        if ready > upto {
            upto = ready;
            m.lock().unwrap().upto = upto;
        }
    }
}

/// 13:15:6k: a run's file or its report, sent in order by the upload thread; `Flush` answers once all before it
/// are sent.
enum Up {
    File(String, PathBuf),
    Run(FilmRun),
    Flush(std::sync::mpsc::Sender<()>),
}

/// 13:15:6k: the upload thread. After a failure it sends nothing more, and the try fails at its next look.
fn uploader(
    srv: &Server,
    w: &FilmWork,
    rx: std::sync::mpsc::Receiver<Up>,
    failed: &std::sync::Mutex<Option<anyhow::Error>>,
) {
    for up in rx {
        let ok = failed.lock().unwrap().is_none();
        let r = match up {
            Up::Flush(done) => {
                let _ = done.send(());
                continue;
            }
            _ if !ok => continue,
            Up::File(name, path) => srv.upload(w, &name, &path),
            Up::Run(run) => srv.runs(w, &run).map(|_| ()),
        };
        if let Err(e) = r {
            failed.lock().unwrap().get_or_insert(e);
        }
    }
}

/// One try of a date's main film job (13:14:5i to 13:14:5k): from the runs an earlier try kept, draws a run to the
/// plan's horizon whenever the lines allow one, uploads and reports it; a `stay` try asks for more lines, up to
/// 10 minutes without one; once the date has ended and every frame is drawn, mixes the sound, joins the runs and
/// delivers the video. A try that cannot go on pauses. Voicing, drawing and uploading run as a pipeline (13:15:6k).
pub fn live(srv: &Server, w0: &FilmWork, root: &Path, api: Option<&ElevenLabs>) -> Result<Live> {
    let t0 = Instant::now();
    let mut w = w0.clone();
    let dir = root.join(format!("film-{}-{}", w.date_id, w.attempt));
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    std::fs::create_dir_all(&dir)?;
    srv.progress(&w, "preparing", 0, 0, None)?;
    let fetch = |f: &FilmFile, name: &str| -> Result<PathBuf> {
        let p = dir.join(name);
        srv.fetch(&f.url, &p)?;
        Ok(p)
    };
    // 13:15:6k: the art and the song at once
    let (scene, left, right, song) = std::thread::scope(|s| {
        let scene = s.spawn(|| fetch(&w.scene_pack, "scene.tar.zst"));
        let left = s.spawn(|| fetch(&w.atlases[0], "left.tar.zst"));
        let right = s.spawn(|| fetch(&w.atlases[1], "right.tar.zst"));
        let song = s.spawn(|| w.song.as_ref().map(|s| fetch(s, "song.mp3")).transpose());
        fn j<T>(h: std::thread::ScopedJoinHandle<'_, Result<T>>) -> Result<T> {
            h.join().map_err(|_| anyhow!("a fetch panicked"))?
        }
        Ok::<_, anyhow::Error>((j(scene)?, j(left)?, j(right)?, j(song)?))
    })?;
    let mut have = HashMap::new();
    for f in &w.speech {
        let p = fetch(f, "speech.tmp")?;
        if f.name.ends_with(".json") {
            have.insert(f.name.clone(), serde_json::from_slice(&std::fs::read(&p)?)?);
        }
        let _ = std::fs::remove_file(&p);
    }
    let fetch_s = t0.elapsed().as_secs_f64();
    let kept = Kept {
        have,
        server: Some((srv, w0)),
        dir: dir.clone(),
    };
    let back = load_backend(&scene, &left, &right, !w.voiced, w.solo)?;
    let voices = format!("{:?}", w.voices);
    // 13:15:6i: a voiced date's runs carry its sound, over its song
    let sound = if w.voiced {
        format!(
            "voiced sound-1 {}",
            w.song.as_ref().map_or("", |s| s.name.as_str())
        )
    } else {
        "captioned".into()
    };
    let key = crate::runs::key(&[crate::FILM_VERSION, &back.name(), &w.art, &sound, &voices]);
    let mut mix = match (w.voiced, &song) {
        (false, _) => None,
        (true, Some(s)) => Some(Mix::new(crate::sound::decode(s, crate::sound::SR)?)),
        (true, None) => Some(Mix::new(vec![])),
    };
    let base = format!("live-{key}");
    let shared: Shared = Default::default();
    let failed = std::sync::Mutex::new(None);
    let (up_tx, up_rx) = std::sync::mpsc::channel::<Up>();
    let r = std::thread::scope(|sc| {
        if w.voiced {
            let shared = &shared;
            sc.spawn(move || voicer(shared, api, kept));
        }
        sc.spawn(|| uploader(srv, w0, up_rx, &failed));
        let flush_uploads = || -> Result<()> {
            let (tx, rx) = std::sync::mpsc::channel();
            up_tx
                .send(Up::Flush(tx))
                .map_err(|_| anyhow!("the upload thread stopped"))?;
            rx.recv().map_err(|_| anyhow!("the upload thread stopped"))?;
            match failed.lock().unwrap().take() {
                Some(e) => Err(e),
                None => Ok(()),
            }
        };
        let r = (|| -> Result<Live> {
            let (m, cv) = &shared;
            let mut flush = false;
            let mut held: Vec<Held> = w
                .runs
                .iter()
                .map(|r| Held {
                    run: r.run.clone(),
                    url: Some(r.url.clone()),
                    file: None,
                })
                .collect();
            let mut init: Option<PathBuf> = None;
            let held_init = w.init.clone();
            let mut lines: Vec<Line> = vec![];
            let mut voiced_upto = 0;
            let mut handed: Option<(usize, bool, Option<usize>, bool)> = None;
            let mut quiet = Instant::now();
            let mut render = crate::render::Report {
                frames: 0,
                seconds: 0.0,
                draw_s: 0.0,
                sound_s: 0.0,
                join_s: 0.0,
                fps: 0.0,
                backend: back.name(),
                // the codec every run's encoder takes (13:14:6a: one a date)
                codec: crate::encode::codec()?.to_string(),
                placed: vec![],
            };
            loop {
                if let Some(e) = failed.lock().unwrap().take() {
                    return Err(e);
                }
                // the lines ready to draw: a captioned line as soon as it is said, a voiced one once the voicer has
                // voiced it (13:14:5j, 13:15:6g, 13:15:6k)
                let ready = if w.voiced {
                    let mut g = m.lock().unwrap();
                    if let Some(e) = g.error.take() {
                        return Err(e);
                    }
                    let now = (w.lines.len(), w.ended, w.goodbye_from, w.stream);
                    if handed != Some(now) {
                        g.w = Some(w.clone());
                        g.version += 1;
                        g.busy = true;
                        handed = Some(now);
                        cv.notify_all();
                    }
                    lines.extend(g.fresh.drain(..));
                    g.upto
                } else {
                    let turns = turns(&w);
                    let r = w.lines.len();
                    lines.extend((voiced_upto..r).map(|i| voice::captioned_line(&turns[i], i)));
                    r
                };
                voiced_upto = ready;
                // the runs still good for these lines, from the first frame on (13:14:5f)
                let mut next = 0;
                let good = held
                    .iter()
                    .take_while(|h| {
                        let ok = h.run.key == key
                            && h.run.first == next
                            && h.run.lines <= lines.len()
                            && crate::runs::lines_hash(&lines[..h.run.lines]) == h.run.lines_hash;
                        if ok {
                            next += h.run.frames;
                        }
                        ok
                    })
                    .count();
                held.truncate(good);
                let ended = w.ended && ready == w.lines.len();
                let date = DateDir {
                    dir: dir.clone(),
                    lines: lines.clone(),
                    names: w.names.clone(),
                    setting: Some(w.scene.clone()),
                    captions: !w.voiced,
                };
                let plan = crate::render::plan_open(&date, &back, w.seed, ended)?;
                // 13:15:6j: a stream's tail is drawn to the horizon while the next line is awaited
                let end = if flush {
                    crate::runs::tail_end(&plan)
                } else {
                    crate::runs::run_end(&plan, next)
                };
                flush = false;
                if let Some(mx) = mix.as_mut() {
                    for p in &plan.lines {
                        if let Some(v) = lines
                            .iter()
                            .find(|l| l.i == p.i)
                            .and_then(|l| l.voice.as_ref())
                        {
                            mx.add_line(p.i, p.start, &v.pcm);
                        }
                    }
                    if let Some(s) = plan.seconds() {
                        mx.end_at(
                            s,
                            (crate::sound::packet_at(next) * crate::sound::PACKET) as usize,
                        );
                    }
                }
                if end > next {
                    let t = Instant::now();
                    let mut last = Instant::now();
                    let seq = crate::runs::fragments_before(held.iter().map(|h| h.run.frames));
                    let d = crate::runs::draw(
                        &plan,
                        &back,
                        next,
                        end,
                        &dir.join(format!("run-{next}")),
                        seq,
                        mix.as_ref(),
                        &mut |done, total| {
                            if last.elapsed() < REPORT_EVERY {
                                return Ok(());
                            }
                            last = Instant::now();
                            let rate = done as f64 / t.elapsed().as_secs_f64().max(0.001);
                            srv.progress(
                                &w,
                                "rendering",
                                done,
                                total,
                                Some((total - done) as f64 / rate.max(0.001)),
                            )
                        },
                    )?;
                    render.frames += d.frames;
                    render.draw_s += t.elapsed().as_secs_f64();
                    // 13:15:6k: uploaded and reported in order while the next run is drawn
                    let send = |u: Up| {
                        up_tx
                            .send(u)
                            .map_err(|_| anyhow!("the upload thread stopped"))
                    };
                    if init.is_none() {
                        send(Up::File(format!("{base}/init.mp4"), d.init.clone()))?;
                        init = Some(d.init.clone());
                    }
                    send(Up::File(
                        format!("{base}/{}", crate::runs::run_name(next)),
                        d.body.clone(),
                    ))?;
                    let run = FilmRun {
                        key: key.clone(),
                        first: next,
                        frames: d.frames,
                        lines: lines.len(),
                        lines_hash: crate::runs::lines_hash(&lines),
                    };
                    send(Up::Run(run.clone()))?;
                    eprintln!(
                        "  run {next}..{end} ({} lines) drawn in {:.1} s",
                        lines.len(),
                        t.elapsed().as_secs_f64()
                    );
                    held.push(Held {
                        run,
                        url: None,
                        file: Some(d.body),
                    });
                }
                if ended {
                    flush_uploads()?;
                    let mut secs = plan.seconds().unwrap_or(0.0);
                    // 13:15:6g: a streamed date showed every line; its recording stops after the lines it keeps.
                    let cut = w.keep_lines.filter(|k| *k > 0 && *k < plan.lines.len());
                    if let Some(k) = cut {
                        secs = secs.min(plan.lines[k - 1].end + 2.0);
                    }
                    let init = match init {
                        Some(p) => p,
                        None => fetch(
                            held_init
                                .as_ref()
                                .ok_or_else(|| anyhow!("no init for the kept runs"))?,
                            "init.mp4",
                        )?,
                    };
                    let mut parts = vec![init];
                    for h in &held {
                        match (&h.file, &h.url) {
                            (Some(f), _) => parts.push(f.clone()),
                            (None, Some(u)) => {
                                let p = dir.join(crate::runs::run_name(h.run.first));
                                srv.fetch(u, &p)?;
                                parts.push(p);
                            }
                            (None, None) => bail!("a run with no file"),
                        }
                    }
                    let out = dir.join("film.mp4");
                    if mix.is_some() && cut.is_none() {
                        // 13:15:6i: the runs carry the sound; the recording is the runs joined, nothing mixed again
                        let t = Instant::now();
                        crate::encode::join_copy(&parts, &out)?;
                        render.join_s = t.elapsed().as_secs_f64();
                    } else {
                        let t = Instant::now();
                        let wav = dir.join("sound.wav");
                        crate::render::sound_of(&date, &plan, secs, song.as_deref(), &wav)?;
                        render.sound_s = t.elapsed().as_secs_f64();
                        let t = Instant::now();
                        crate::encode::join(&parts, &wav, &out)?;
                        render.join_s = t.elapsed().as_secs_f64();
                    }
                    render.seconds = secs;
                    render.fps = render.frames as f64 / render.draw_s.max(0.001);
                    render.placed = plan.lines.clone();
                    let t = Instant::now();
                    let bytes = std::fs::metadata(&out)?.len();
                    srv.upload(&w, &format!("upload-{}.mp4", w.attempt), &out)?;
                    srv.finished(&w, bytes)?;
                    let upload_s = t.elapsed().as_secs_f64();
                    let reel_s = send_reel(srv, &w, &out, &dir.join("reel"), &render.placed);
                    return Ok(Live::Delivered(Done {
                        date_id: w.date_id.to_string(),
                        attempt: w.attempt,
                        fetch_s,
                        speech_s: 0.0,
                        load_s: 0.0,
                        render,
                        upload_s,
                        reel_s,
                        total_s: t0.elapsed().as_secs_f64(),
                        bytes,
                    }));
                }
                let drawn = held.last().map_or(0, |h| h.run.first + h.run.frames);
                let tail = w.stream && crate::runs::tail_end(&plan) > drawn;
                // 13:15:6k: while the voicer is at work, wait for its next group rather than the date's next line,
                // taking any line said meanwhile; a stream's tail is drawn when no new group came
                let voicing = w.voiced && {
                    let g = m.lock().unwrap();
                    g.busy || !g.fresh.is_empty()
                };
                if voicing {
                    let got = {
                        let g = m.lock().unwrap();
                        let (g, _) = cv
                            .wait_timeout_while(g, Duration::from_secs(2), |g| {
                                g.busy && g.fresh.is_empty() && g.error.is_none()
                            })
                            .unwrap();
                        !g.fresh.is_empty()
                    };
                    let l = srv.lines_wait(&w, w.lines.len(), 0)?;
                    if l.lines.len() > w.lines.len() || l.ended != w.ended {
                        quiet = Instant::now();
                    }
                    w.lines = l.lines;
                    w.ended = l.ended;
                    w.goodbye_from = l.goodbye_from;
                    w.keep_lines = l.keep_lines;
                    w.stream = l.stream;
                    flush = !got && tail;
                    continue;
                }
                // a `stay` try waits for more lines; any try first takes those said while it drew (13:14:5k), and
                // a stream with none draws its tail before it waits (13:15:6j)
                let stay = w.kind == "stay" && quiet.elapsed() < STAY_FOR;
                let l = srv.lines_wait(&w, w.lines.len(), if stay && !tail { 50 } else { 0 })?;
                let more = l.lines.len() > w.lines.len() || l.ended != w.ended;
                if more {
                    quiet = Instant::now();
                }
                w.lines = l.lines;
                w.ended = l.ended;
                w.goodbye_from = l.goodbye_from;
                w.keep_lines = l.keep_lines;
                w.stream = l.stream;
                if !more && tail {
                    flush = true;
                    continue;
                }
                if more || stay {
                    continue;
                }
                flush_uploads()?;
                srv.pause(&w)?;
                let frames = held.last().map_or(0, |h| h.run.first + h.run.frames);
                return Ok(Live::Paused {
                    runs: held.len(),
                    frames,
                });
            }
        })();
        // stop the voicer and let the upload thread finish what it was given
        {
            let (m, cv) = &shared;
            m.lock().unwrap().stop = true;
            cv.notify_all();
        }
        drop(up_tx);
        r
    });
    let _ = std::fs::remove_dir_all(&dir);
    r
}

/// One try of a claimed film job, from fetching its art to `finished`.
pub fn run(srv: &Server, w: &FilmWork, root: &Path, api: Option<&ElevenLabs>) -> Result<Done> {
    let t0 = Instant::now();
    let dir = root.join(format!("film-{}-{}", w.date_id, w.attempt));
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    std::fs::create_dir_all(&dir)?;
    srv.progress(w, "preparing", 0, 0, None)?;
    let fetch = |f: &FilmFile, name: &str| -> Result<PathBuf> {
        let p = dir.join(name);
        srv.fetch(&f.url, &p)?;
        Ok(p)
    };
    let scene = fetch(&w.scene_pack, "scene.tar.zst")?;
    let left = fetch(&w.atlases[0], "left.tar.zst")?;
    let right = fetch(&w.atlases[1], "right.tar.zst")?;
    let song = w.song.as_ref().map(|s| fetch(s, "song.mp3")).transpose()?;
    let mut have = HashMap::new();
    for f in &w.speech {
        let p = fetch(f, "speech.tmp")?;
        have.insert(f.name.clone(), serde_json::from_slice(&std::fs::read(&p)?)?);
        let _ = std::fs::remove_file(&p);
    }
    let fetch_s = t0.elapsed().as_secs_f64();
    let t1 = Instant::now();
    let mut kept = Kept {
        have,
        server: Some((srv, w)),
        dir: dir.clone(),
    };
    let lines = prepare(w, api, &mut kept, &mut |m| {
        eprintln!("{m}")
    })?;
    let speech_s = t1.elapsed().as_secs_f64();
    srv.progress(w, "preparing", 0, 0, None)?;
    let t2 = Instant::now();
    let back = load_backend(&scene, &left, &right, !w.voiced, w.solo)?;
    let load_s = t2.elapsed().as_secs_f64();
    let date = DateDir {
        dir: dir.clone(),
        lines,
        names: w.names.clone(),
        setting: Some(w.scene.clone()),
        captions: !w.voiced,
    };
    let out = dir.join("film.mp4");
    let mut last = Instant::now();
    let started = Instant::now();
    let render = crate::render::render_with(
        &date,
        &back,
        song.as_deref(),
        &dir.join("work"),
        &out,
        None,
        w.seed,
        &mut |done, total| {
            if last.elapsed() < REPORT_EVERY {
                return Ok(());
            }
            last = Instant::now();
            let rate = done as f64 / started.elapsed().as_secs_f64().max(0.001);
            let left = (total - done) as f64 / rate.max(0.001);
            srv.progress(w, "rendering", done, total, Some(left))
        },
    )?;
    drop(back);
    let t3 = Instant::now();
    let bytes = std::fs::metadata(&out)?.len();
    srv.upload(w, &format!("upload-{}.mp4", w.attempt), &out)?;
    srv.finished(w, bytes)?;
    let upload_s = t3.elapsed().as_secs_f64();
    let reel_s = send_reel(srv, w, &out, &dir.join("reel"), &render.placed);
    let done = Done {
        date_id: w.date_id.to_string(),
        attempt: w.attempt,
        fetch_s,
        speech_s,
        load_s,
        render,
        upload_s,
        reel_s,
        total_s: t0.elapsed().as_secs_f64(),
        bytes,
    };
    let _ = std::fs::remove_dir_all(&dir);
    Ok(done)
}

/// 13:14:5l: the reel's files made from the delivered video and sent one by one; a failure is only logged, since
/// the video is already delivered. Returns the seconds it took.
pub fn send_reel(
    srv: &Server,
    w: &FilmWork,
    mp4: &Path,
    dir: &Path,
    placed: &[crate::plan::Placed],
) -> f64 {
    let t = Instant::now();
    let sent = crate::reel::web_files(mp4, dir, placed, &w.names, w.voiced).and_then(|files| {
        for f in &files {
            srv.reel(w, f)?;
        }
        Ok(files.len())
    });
    match sent {
        Ok(n) => eprintln!(
            "  {n} reel files made and sent in {:.1} s",
            t.elapsed().as_secs_f64()
        ),
        Err(e) => eprintln!("  reel files not made: {e:#}"),
    }
    t.elapsed().as_secs_f64()
}

/// The scene pack and the two atlases loaded and prepared for drawing (13:14:3i), on the backend
/// `DMA_FILM_BACKEND` names (13:14:1f: `cpu` by default, `gpu` on an L4, falling back to the CPU without one).
/// `solo` (14:2:1x) draws one seat's figure alone, always on the CPU: the GPU backend draws both seats.
pub fn load_backend(scene: &Path, left: &Path, right: &Path, captions: bool, solo: Option<usize>) -> Result<Backend> {
    let (sc, (l, r)) = rayon::join(
        || Scene::load(scene),
        || rayon::join(|| Character::load(left), || Character::load(right)),
    );
    let cap = if captions {
        Some(Captioner::load(&font_path().ok_or_else(|| {
            anyhow!("no caption font found (DMA_FILM_FONT)")
        })?)?)
    } else {
        None
    };
    let cpu = Cpu::new(sc?, l?, r?, cap)?.solo(solo);
    let back = if solo.is_some() { Backend::Cpu(cpu) } else { Backend::from_env(cpu)? };
    eprintln!("  drawing on {}", back.name());
    Ok(back)
}

/// Claims and draws one job: the try's outcome is reported to the server (a 409 or 410 stops quietly). Returns whether a
/// job was claimed.
pub fn once(srv: &Server, root: &Path, api: Option<&ElevenLabs>) -> Result<bool> {
    let Some(w) = srv.claim()? else {
        return Ok(false);
    };
    // 13:14:7h: on a host without our secrets, the key comes with the ticketed claim.
    let handed = match api {
        None => w
            .voice_key
            .clone()
            .filter(|k| !k.trim().is_empty())
            .map(|k| ElevenLabs::new(k.trim().to_string())),
        Some(_) => None,
    };
    let api = api.or(handed.as_ref());
    eprintln!(
        "date {} try {} ({}, {:?}, {} lines)",
        w.date_id,
        w.attempt,
        if w.voiced { "voiced" } else { "captioned" },
        w.purpose,
        w.lines.len()
    );
    // 13:14:10n: shadows are no longer drawn; the server hands out main jobs only.
    let tried = match w.purpose {
        FilmPurpose::Shadow => Err(anyhow!("shadow jobs are no longer drawn (13:14:10n)")),
        FilmPurpose::Main => live(srv, &w, root, api),
    };
    match tried {
        Ok(Live::Delivered(d)) => println!("{}", serde_json::to_string(&d)?),
        Ok(Live::Paused { runs, frames }) => {
            eprintln!("  paused with {runs} runs, {frames} frames drawn")
        }
        Err(e) if e.is::<Superseded>() => {
            eprintln!("  the claim was taken over; stopping this try")
        }
        Err(e) if e.is::<Gone>() => {
            eprintln!("  the date was erased; stopping this try")
        }
        Err(e) => {
            eprintln!("  failed: {e:#}");
            srv.fail(&w, &format!("{e:#}"));
            return Err(e);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 13:14:7i: 409 and 410 stop a try quietly; nothing else does.
    #[test]
    fn stopping_answers() {
        assert!(stop_for(409).is_some_and(|e| e.is::<Superseded>()));
        assert!(stop_for(410).is_some_and(|e| e.is::<Gone>()));
        for st in [200, 400, 401, 403, 404, 500] {
            assert!(stop_for(st).is_none(), "{st}");
        }
    }

    fn work(slots: &[usize]) -> FilmWork {
        let file = json!({"name": "x", "url": "/x"});
        serde_json::from_value(json!({
            "date_id": "00000000-0000-0000-0000-000000000001", "attempt": 1, "purpose": "main", "kind": "stay",
            "voiced": true, "seed": 1, "scene": "s", "names": ["Ada", "Bram"],
            "lines": slots.iter().enumerate().map(|(i, s)| json!({"say": format!("line {i}"), "tone": "warm",
                "action": "none", "slot": s})).collect::<Vec<_>>(),
            "ended": false, "voices": [null, null], "scene_pack": file, "atlases": [file, file], "song": null,
            "speech": [], "stream": true,
        }))
        .unwrap()
    }

    fn kept() -> Kept<'static> {
        Kept {
            have: HashMap::new(),
            server: None,
            dir: PathBuf::new(),
        }
    }

    fn keep(k: &mut Kept, w: &FilmWork, g: &[usize]) {
        let t = turns(w);
        let v = voice::voices_of(&w.voices);
        let name = if g.len() == 1 {
            voice::speak_name(&voice::voiced(&t[g[0]]), &v[t[g[0]].slot])
        } else {
            voice::dialogue_name(
                &g.iter()
                    .map(|&i| (voice::voiced(&t[i]), v[t[i].slot].clone()))
                    .collect::<Vec<_>>(),
            )
        };
        k.have.insert(name, json!({}));
    }

    /// 13:15:6d, 13:15:6g: a line alone when it is the newest, a line and its reply together when both are in hand,
    /// and whatever is kept as it was voiced, so a later try never pays for a line again.
    #[test]
    fn a_streamed_date_is_voiced_a_line_or_an_exchange_at_a_time() {
        let w = work(&[0, 1, 0, 1, 1, 0, 1]);
        let mut k = kept();
        // the newest line alone; two in hand from different seats together; the same seat twice apart
        assert_eq!(stream_groups(&w, 0, 1, &k), vec![vec![0]]);
        assert_eq!(stream_groups(&w, 0, 2, &k), vec![vec![0, 1]]);
        assert_eq!(stream_groups(&w, 3, 5, &k), vec![vec![3], vec![4]]);
        assert_eq!(
            stream_groups(&w, 0, 7, &k),
            vec![vec![0, 1], vec![2, 3], vec![4, 5], vec![6]]
        );
        // what an earlier try voiced is grouped as it was: line 0 alone, 1 with 2, 3 alone
        keep(&mut k, &w, &[0]);
        keep(&mut k, &w, &[1, 2]);
        keep(&mut k, &w, &[3]);
        assert_eq!(
            stream_groups(&w, 0, 5, &k),
            vec![vec![0], vec![1, 2], vec![3], vec![4]]
        );
        // a line is not paired with a reply already voiced alone
        let mut k = kept();
        keep(&mut k, &w, &[1]);
        assert_eq!(stream_groups(&w, 0, 3, &k), vec![vec![0], vec![1], vec![2]]);
        // a 1,800-character run voiced before the stream was bought is kept whole
        let mut k = kept();
        keep(&mut k, &w, &[0, 1, 2, 3, 4, 5, 6]);
        assert_eq!(stream_groups(&w, 0, 7, &k), vec![vec![0, 1, 2, 3, 4, 5, 6]]);
    }
}
