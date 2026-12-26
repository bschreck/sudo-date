//! Implements 13:14:10d, 13:14:5e, 13:14:10k, 13:14:7k: a whole date's video drawn offline from an already prepared
//! date folder: every line pushed into the `plan` (13:14:4), the date ended, each frame drawn by the date's
//! `draw::Backend` (`draw::Cpu`, or `draw::Gpu`, 13:14:10j) straight into the encoder (several frames drawn at once
//! and handed over in order, no picture on disk), the sound mixed
//! in one pass (`sound`), and the segments joined with it (`encode`). `timeline.json` records the placed lines.

use crate::date::DateDir;
use crate::draw::{Backend, H, W};
use crate::encode::{self, Encoder, FPS};
use crate::plan::{Line, Plan};
use crate::sound;
use anyhow::Result;
use rayon::prelude::*;
use std::path::Path;
use std::sync::mpsc;
use std::time::Instant;

/// The date's seed (`render.build`'s default).
pub const SEED: u64 = 7;

/// What a render measured.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Report {
    pub frames: u64,
    pub seconds: f64,
    pub draw_s: f64,
    pub sound_s: f64,
    pub join_s: f64,
    pub fps: f64,
    pub backend: String,
    pub codec: String,
    /// Where each line was placed: the reel's captions and poster are timed from it (13:14:5l).
    #[serde(skip)]
    pub placed: Vec<crate::plan::Placed>,
}

/// The plan of a whole date: every line pushed, then ended.
pub fn plan(date: &DateDir, back: &Backend) -> Result<Plan> {
    plan_seeded(date, back, SEED)
}

/// The same with the date's own seed (13:14:7i).
pub fn plan_seeded(date: &DateDir, back: &Backend, seed: u64) -> Result<Plan> {
    plan_open(date, back, seed, true)
}

/// The plan of the lines so far, ended only when the date has (13:14:5i: a run is drawn to its horizon).
pub fn plan_open(date: &DateDir, back: &Backend, seed: u64, ended: bool) -> Result<Plan> {
    let [l, r] = back.cast();
    let mut p = Plan::new(
        seed,
        [l.sip, r.sip],
        [l.raise, r.raise],
        date.names.clone(),
        date.captions,
    );
    for m in &date.lines {
        p.push(m.clone())?;
    }
    if ended {
        p.end();
    }
    Ok(p)
}

/// The date's sound, `secs` long: each voiced line where the plan placed it, over the song (13:14:6), into `wav`.
pub fn sound_of(
    date: &DateDir,
    plan: &Plan,
    secs: f64,
    song: Option<&Path>,
    wav: &Path,
) -> Result<()> {
    let voiced: Vec<(f64, &crate::lipsync::Pcm)> = plan
        .lines
        .iter()
        .filter_map(|p| {
            let m: &Line = date.lines.iter().find(|m| m.i == p.i)?;
            Some((p.start, &m.voice.as_ref()?.pcm))
        })
        .collect();
    let (mut mix, spans) = sound::dialogue(secs, &voiced);
    if let Some(s) = song {
        let bed = sound::bed(&sound::decode(s, sound::SR)?, mix.len(), sound::SR, &spans);
        mix.iter_mut().zip(bed).for_each(|(m, b)| *m += b);
    }
    sound::write_wav(wav, &sound::pcm16(&mix), sound::SR)
}

/// Draws `plan` from frame 0 to `seconds` into segments under `work/segments`, mixes the sound over `song`, and
/// writes `out`.
pub fn render(
    date: &DateDir,
    back: &Backend,
    song: Option<&Path>,
    work: &Path,
    out: &Path,
    seconds: Option<f64>,
) -> Result<Report> {
    render_with(date, back, song, work, out, seconds, SEED, &mut |_, _| {
        Ok(())
    })
}

/// `render` with the date's seed, telling `progress` (frames drawn, frames in all) after each batch; an error from
/// it stops the render (13:14:7k: the claim was taken over).
pub fn render_with(
    date: &DateDir,
    back: &Backend,
    song: Option<&Path>,
    work: &Path,
    out: &Path,
    seconds: Option<f64>,
    seed: u64,
    progress: &mut dyn FnMut(u64, u64) -> Result<()>,
) -> Result<Report> {
    let plan = plan_seeded(date, back, seed)?;
    let total = plan.seconds().unwrap_or(0.0);
    let secs = seconds.map_or(total, |s| s.min(total));
    let n = (secs * FPS as f64) as u64;
    let [l, r] = back.cast();
    let has_l = |p: &str| l.poses.contains_key(p);
    let has_r = |p: &str| r.poses.contains_key(p);
    let seg = work.join("segments");
    if seg.exists() {
        std::fs::remove_dir_all(&seg)?;
    }
    let t0 = Instant::now();
    let mut enc = Encoder::start(&seg, W, H, false)?;
    let codec = enc.codec.to_string();
    let batch = back.batch();
    // the encoder takes frames on its own thread while the next batch is drawn
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(batch * 2);
    let writer = std::thread::spawn(move || -> Result<Encoder> {
        for f in rx {
            enc.push(&f)?;
        }
        Ok(enc)
    });
    let mut a = 0u64;
    let mut err = None;
    while a < n {
        let b = (a + batch as u64).min(n);
        let states: Vec<_> = (a..b)
            .into_par_iter()
            .map(|i| plan.state(i as f64 / FPS as f64, [&has_l, &has_r]))
            .collect();
        match back.draw_many(&states) {
            Ok(fs) => {
                if fs.into_iter().any(|f| tx.send(f.0).is_err()) {
                    break; // the writer stopped: its error is reported below
                }
                if let Err(e) = progress(b, n) {
                    err = Some(e);
                    break;
                }
            }
            Err(e) => {
                err = Some(e);
                break;
            }
        }
        a = b;
    }
    drop(tx);
    let enc = writer
        .join()
        .map_err(|_| anyhow::anyhow!("the encoder thread panicked"))??;
    if let Some(e) = err {
        return Err(e);
    }
    let parts = enc.finish()?;
    let draw_s = t0.elapsed().as_secs_f64();
    let t1 = Instant::now();
    let wav = work.join("sound.wav");
    sound_of(date, &plan, secs, song, &wav)?;
    let sound_s = t1.elapsed().as_secs_f64();
    let t2 = Instant::now();
    encode::join(&parts, &wav, out)?;
    let join_s = t2.elapsed().as_secs_f64();
    let tl = serde_json::json!({
        "film_version": crate::FILM_VERSION,
        "seconds": secs,
        "song": song.and_then(|s| s.file_name()).map(|s| s.to_string_lossy().to_string()),
        "scene": back.scene().slug,
        "lines": plan.lines.iter().map(|p| serde_json::json!({
            "start": (p.start * 1000.0).round() / 1000.0, "seconds": ((p.end - p.start) * 1000.0).round() / 1000.0,
            "i": p.i, "speaker": crate::plan::SLOTS[p.who], "text": p.text})).collect::<Vec<_>>(),
    });
    std::fs::write(
        work.join("timeline.json"),
        serde_json::to_string_pretty(&tl)?,
    )?;
    Ok(Report {
        frames: n,
        seconds: secs,
        draw_s,
        sound_s,
        join_s,
        fps: n as f64 / draw_s,
        backend: back.name(),
        codec,
        placed: plan.lines.clone(),
    })
}
