//! Implements 13:14:5a, 13:14:5i, 13:14:5f, 13:14:10f, 13:14:10j, 13:15:6i, 13:15:6j: a date's video drawn a run
//! at a time, on the date's `draw::Backend` (CPU or GPU). A run is the frames from where the last run ended to the
//! plan's horizon, cut down to whole 2 s segments of the run (all of it once the date has ended, or a stream's tail,
//! 13:15:6j), encoded by its own `encode::Encoder` and kept as one file, `run-<first frame>.m4s`: its fragments in
//! order, their decode times (`tfdt`) moved on by the run's first frame and their sequence numbers (`mfhd`) by the
//! fragments before it, so the runs of a date followed one after another are the fragments one encoder would have
//! written. Every run starts on a closed group of pictures and every encoder writes the same `init.mp4`, so the
//! final video is the first init and the runs joined as they are, muxed with the sound (13:14:6b); a voiced run
//! carries its own stretch of the sound (13:15:6i), so its date's video is the runs joined and nothing more.

use crate::draw::{Backend, H, W};
use crate::encode::{Encoder, FPS, GOP};
use crate::plan::{Line, Plan};
use crate::sound::{Mix, packet_at};
use anyhow::{Context, Result, anyhow, bail};
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

/// One run as drawn: its first frame and length, and the files the encoder left.
#[derive(Clone, Debug)]
pub struct Drawn {
    pub first: u64,
    pub frames: u64,
    pub init: PathBuf,
    /// The run's fragments, shifted to the date's timeline.
    pub body: PathBuf,
}

/// The frame a run from frame `from` may end on: the horizon cut down to whole segments of the run, or the end of
/// an ended date.
pub fn run_end(plan: &Plan, from: u64) -> u64 {
    match plan.seconds() {
        Some(s) => (s * FPS as f64) as u64,
        None => {
            let h = tail_end(plan);
            if h <= from {
                return from;
            }
            from + (h - from) / GOP as u64 * GOP as u64
        }
    }
}

/// 13:15:6j: the frame a stream's tail may be drawn to while the next line is awaited: the horizon itself.
pub fn tail_end(plan: &Plan) -> u64 {
    match plan.seconds() {
        Some(s) => (s * FPS as f64) as u64,
        None => (plan.horizon() * FPS as f64 + 1e-6).floor() as u64,
    }
}

/// 13:15:6j: the fragments of runs of these lengths, which the next run's sequence numbers follow.
pub fn fragments_before(frames: impl IntoIterator<Item = u64>) -> u32 {
    frames
        .into_iter()
        .map(|f| f.div_ceil(GOP as u64) as u32)
        .sum()
}

/// The name a run is kept by (13:14:5i).
pub fn run_name(first: u64) -> String {
    format!("run-{first:07}.m4s")
}

/// A hash of the lines a run shows: each line's speaker, text and length (13:14:5f).
pub fn lines_hash(lines: &[Line]) -> String {
    let mut h = Sha256::new();
    for l in lines {
        h.update(format!("{}\u{1f}{}\u{1f}{:.3}\u{1e}", l.speaker, l.text, l.seconds).as_bytes());
    }
    hex16(&h.finalize())
}

/// The first 16 hex digits of SHA-256 of `parts` (13:14:5i: `live-<key>`).
pub fn key(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update([0x1f]);
    }
    hex16(&h.finalize())
}

fn hex16(b: &[u8]) -> String {
    b[..8].iter().map(|x| format!("{x:02x}")).collect()
}

/// Draws frames `first..last` of `plan` as one run into `dir`; `progress` hears (frames drawn, frames in the run).
pub fn draw(
    plan: &Plan,
    back: &Backend,
    first: u64,
    last: u64,
    dir: &Path,
    seq: u32,
    sound: Option<&Mix>,
    progress: &mut dyn FnMut(u64, u64) -> Result<()>,
) -> Result<Drawn> {
    if last <= first {
        bail!("a run has frames ({first}..{last})");
    }
    if dir.exists() {
        std::fs::remove_dir_all(dir)?;
    }
    let seg = dir.join("enc");
    let mut enc = Encoder::start(&seg, W, H, sound.is_some())?;
    let [l, r] = back.cast();
    let has_l = |p: &str| l.poses.contains_key(p);
    let has_r = |p: &str| r.poses.contains_key(p);
    let batch = back.batch();
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(batch * 2);
    let writer = std::thread::spawn(move || -> Result<Encoder> {
        for f in rx {
            enc.push(&f)?;
        }
        Ok(enc)
    });
    let n = last - first;
    let (mut a, mut err) = (first, None);
    while a < last {
        let b = (a + batch as u64).min(last);
        let states: Vec<_> = (a..b)
            .into_par_iter()
            .map(|i| plan.state(i as f64 / FPS as f64, [&has_l, &has_r]))
            .collect();
        match back.draw_many(&states) {
            Ok(fs) => {
                if fs.into_iter().any(|f| tx.send(f.0).is_err()) {
                    break;
                }
                if let Err(e) = progress(b - first, n) {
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
        .map_err(|_| anyhow!("the encoder thread panicked"))??;
    if let Some(e) = err {
        return Err(e);
    }
    let parts = enc.finish()?;
    let init = dir.join("init.mp4");
    std::fs::copy(&parts[0], &init)?;
    let scale = timescale(&std::fs::read(&init)?)?;
    let mut body = vec![];
    for p in &parts[1..] {
        body.extend(std::fs::read(p)?);
    }
    shift(&mut body, first, scale, seq)?;
    // 13:15:6i: a voiced run carries its stretch of the date's sound
    if let Some(mix) = sound {
        let packets =
            crate::sound::packets(mix, packet_at(first), packet_at(last), &dir.join("sound"))?;
        body = crate::mux::add_sound(&body, first, &packets)?;
        let with = crate::mux::init_with_sound(&std::fs::read(&init)?)?;
        std::fs::write(&init, with)?;
    }
    let out = dir.join(run_name(first));
    std::fs::write(&out, body)?;
    std::fs::remove_dir_all(&seg).ok();
    Ok(Drawn {
        first,
        frames: n,
        init,
        body: out,
    })
}

/// A box: its type, where it starts, where its body starts, and where it ends.
pub(crate) type MpBox = ([u8; 4], usize, usize, usize);

/// The boxes of `b` from `at` to `end`.
pub(crate) fn boxes(b: &[u8], at: usize, end: usize) -> Result<Vec<MpBox>> {
    let mut out = vec![];
    let mut i = at;
    while i + 8 <= end {
        let size32 = u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) as usize;
        let kind: [u8; 4] = b[i + 4..i + 8].try_into().unwrap();
        let (size, body) = match size32 {
            1 => {
                let s = u64::from_be_bytes(
                    b.get(i + 8..i + 16)
                        .ok_or_else(|| anyhow!("a cut box"))?
                        .try_into()
                        .unwrap(),
                ) as usize;
                (s, i + 16)
            }
            0 => (end - i, i + 8),
            s => (s, i + 8),
        };
        if size < 8 || i + size > end {
            bail!("a malformed box at {i}");
        }
        out.push((kind, i, body, i + size));
        i += size;
    }
    Ok(out)
}

pub(crate) fn child(
    b: &[u8],
    at: usize,
    end: usize,
    kind: &[u8; 4],
) -> Result<Option<(usize, usize)>> {
    Ok(boxes(b, at, end)?
        .into_iter()
        .find(|x| &x.0 == kind)
        .map(|x| (x.2, x.3)))
}

/// The video track's timescale, from the init's `moov/trak/mdia/mdhd`.
pub fn timescale(init: &[u8]) -> Result<u32> {
    let n = init.len();
    let (ms, me) = child(init, 0, n, b"moov")?.ok_or_else(|| anyhow!("no moov"))?;
    let (ts, te) = child(init, ms, me, b"trak")?.ok_or_else(|| anyhow!("no trak"))?;
    let (ds, de) = child(init, ts, te, b"mdia")?.ok_or_else(|| anyhow!("no mdia"))?;
    let (hs, _) = child(init, ds, de, b"mdhd")?.ok_or_else(|| anyhow!("no mdhd"))?;
    let at = if init[hs] == 1 {
        hs + 4 + 16
    } else {
        hs + 4 + 8
    };
    Ok(u32::from_be_bytes(init[at..at + 4].try_into()?))
}

/// Moves every fragment of `b` on by `frames` frames and `seq` sequence numbers, in place.
pub fn shift(b: &mut [u8], frames: u64, scale: u32, seq: u32) -> Result<()> {
    let dt = frames * scale as u64 / FPS as u64;
    let n = b.len();
    for (kind, _, ms, me) in boxes(b, 0, n)? {
        if &kind != b"moof" {
            continue;
        }
        for (k, _, s, e) in boxes(b, ms, me)? {
            if &k == b"mfhd" {
                let at = s + 4;
                let v = u32::from_be_bytes(b[at..at + 4].try_into()?) + seq;
                b[at..at + 4].copy_from_slice(&v.to_be_bytes());
            } else if &k == b"traf" {
                let (ts, _) =
                    child(b, s, e, b"tfdt")?.ok_or_else(|| anyhow!("a fragment without tfdt"))?;
                let at = ts + 4;
                if b[ts] == 1 {
                    let v = u64::from_be_bytes(b[at..at + 8].try_into()?) + dt;
                    b[at..at + 8].copy_from_slice(&v.to_be_bytes());
                } else {
                    let v = u32::from_be_bytes(b[at..at + 4].try_into()?) as u64 + dt;
                    let v = u32::try_from(v).context("a decode time past 32 bits")?;
                    b[at..at + 4].copy_from_slice(&v.to_be_bytes());
                }
            }
        }
    }
    Ok(())
}
