//! Implements 13:14:5l, 13:7:2d: the reel's web-sized files of a drawn date, ported from
//! `dma_studio.date.reel.web_files` so the film worker delivers exactly what the Python worker does:
//! - `web.mp4`: 960x540 H.264 (crf 28, main profile, faststart) with 96 kb/s AAC;
//! - `poster.jpg`: one 960x540 frame from early in the first line;
//! - `captions.vtt`: WebVTT cues of who says what, only for a voiced date (a captioned one has them burned in).

use crate::caption::wrap;
use crate::plan::{Placed, SLOTS};
use crate::voice::display;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;

pub const WEB_W: u32 = 960;
pub const WEB_H: u32 = 540;
pub const CRF: u32 = 28;
/// Seconds a cue stays after its line, as the burned-in captions do (`render.CAPTION_HOLD`).
pub const HOLD: f64 = 0.4;
/// A cue is at most two lines of about 58 characters.
pub const WIDTH: usize = 58;
pub const MAX_LINES: usize = 2;
/// The reel's files, as the server names them (13:7:2d).
pub const FILES: [&str; 3] = ["web.mp4", "poster.jpg", "captions.vtt"];

/// `reel.vtt_time`: `HH:MM:SS.mmm`, the milliseconds rounded half to even as Python's `round`.
pub fn vtt_time(s: f64) -> String {
    let ms = (s.max(0.0) * 1000.0).round_ties_even() as u64;
    let (h, ms) = (ms / 3_600_000, ms % 3_600_000);
    let (m, ms) = (ms / 60_000, ms % 60_000);
    let (sec, ms) = (ms / 1000, ms % 1000);
    format!("{h:02}:{m:02}:{sec:02}.{ms:03}")
}

/// `reel.pages`: the line wrapped and split into cues of at most two lines.
pub fn pages(text: &str) -> Vec<String> {
    let mut lines = wrap(text, WIDTH);
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines.chunks(MAX_LINES).map(|c| c.join(" ")).collect()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The seat's name for a cue: the claim's, else the slot's own name capitalised (`str.title`).
fn name_of(names: &[String; 2], who: usize) -> String {
    if !names[who].is_empty() {
        return names[who].clone();
    }
    let s = SLOTS[who];
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// `reel.captions_vtt`: the date's WebVTT captions from where the plan placed its lines.
pub fn captions_vtt(lines: &[Placed], names: &[String; 2]) -> String {
    let mut cues = vec![];
    for ln in lines {
        let text = display(&ln.text);
        if text.is_empty() {
            continue;
        }
        let dur = ln.end - ln.start;
        let dur = if dur > 0.0 { dur } else { 2.0 };
        let name = name_of(names, ln.who);
        let ps = pages(&text);
        let words: Vec<usize> = ps
            .iter()
            .map(|p| p.split_whitespace().count().max(1))
            .collect();
        let total: usize = words.iter().sum();
        let mut at = ln.start;
        for (k, (p, &w)) in ps.iter().zip(&words).enumerate() {
            let share = dur * w as f64 / total as f64;
            let end = at + share + if k == ps.len() - 1 { HOLD } else { 0.0 };
            cues.push(format!(
                "{} --> {}\n<v {n}>{n}: {}",
                vtt_time(at),
                vtt_time(end),
                esc(p),
                n = esc(&name)
            ));
            at += share;
        }
    }
    format!("WEBVTT\n\n{}\n", cues.join("\n\n"))
}

/// `reel.poster_at`: a moment early in the first line, when someone is talking.
pub fn poster_at(lines: &[Placed]) -> f64 {
    lines.first().map_or(2.0, |l| l.start + 1.2)
}

fn ffmpeg(args: &[&str]) -> Result<()> {
    let out = Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error"])
        .args(args)
        .output()
        .context("ffmpeg could not be started")?;
    if !out.status.success() {
        bail!(
            "ffmpeg failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

/// `reel.web_files`: makes the reel's files for the video `mp4` into `dir` and returns their paths (`captions.vtt`
/// only for a voiced date).
pub fn web_files(
    mp4: &Path,
    dir: &Path,
    lines: &[Placed],
    names: &[String; 2],
    voiced: bool,
) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir)?;
    let (web, poster) = (dir.join("web.mp4"), dir.join("poster.jpg"));
    let scale = format!("scale={WEB_W}:{WEB_H}:flags=lanczos");
    let (src, w, p) = (
        mp4.to_string_lossy(),
        web.to_string_lossy(),
        poster.to_string_lossy(),
    );
    let crf = CRF.to_string();
    ffmpeg(&[
        "-i",
        &src,
        "-vf",
        &scale,
        "-c:v",
        "libx264",
        "-preset",
        "medium",
        "-crf",
        &crf,
        "-profile:v",
        "main",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
        "-b:a",
        "96k",
        "-movflags",
        "+faststart",
        &w,
    ])?;
    let at = format!("{:.2}", poster_at(lines));
    ffmpeg(&[
        "-ss",
        &at,
        "-i",
        &src,
        "-frames:v",
        "1",
        "-vf",
        &scale,
        "-q:v",
        "6",
        &p,
    ])?;
    let mut out = vec![web, poster];
    if voiced {
        let v = dir.join("captions.vtt");
        std::fs::write(&v, captions_vtt(lines, names))?;
        out.push(v);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placed(who: usize, start: f64, end: f64, text: &str) -> Placed {
        Placed {
            i: 0,
            who,
            start,
            end,
            text: text.into(),
        }
    }

    #[test]
    fn times_round_as_python_does() {
        assert_eq!(vtt_time(0.0), "00:00:00.000");
        assert_eq!(vtt_time(-3.0), "00:00:00.000");
        assert_eq!(vtt_time(3725.4567), "01:02:05.457");
        assert_eq!(vtt_time(0.0005), "00:00:00.000"); // half to even
        assert_eq!(vtt_time(0.0015), "00:00:00.002");
    }

    /// The cues `reel.captions_vtt` writes for the same lines (computed with the Python module, 2026-12-10).
    #[test]
    fn cues_match_the_python_module() {
        let lines = vec![
            placed(0, 1.0, 3.5, "[warm] Hello there & <welcome>!"),
            placed(
                1,
                4.2,
                10.2,
                "It is lovely to meet you at last; I have been looking forward to this little café all week long, honestly.",
            ),
            placed(0, 11.0, 12.0, "[laughs]"),
        ];
        let names = ["Ada Bot".to_string(), String::new()];
        assert_eq!(
            captions_vtt(&lines, &names),
            "WEBVTT\n\n\
             00:00:01.000 --> 00:00:03.900\n<v Ada Bot>Ada Bot: Hello there &amp; &lt;welcome&gt;!\n\n\
             00:00:04.200 --> 00:00:10.600\n<v Bram>Bram: It is lovely to meet you at last; I have been looking forward to this little café all week long, honestly.\n"
        );
    }

    #[test]
    fn a_long_line_is_cut_into_cues_of_two_lines_holding_their_share_of_words() {
        let text = "one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen \
                    seventeen eighteen nineteen twenty twentyone twentytwo twentythree twentyfour twentyfive";
        let ps = pages(text);
        assert_eq!(ps.len(), 2);
        assert!(ps.iter().all(|p| p.len() <= 2 * WIDTH + 1));
        let v = captions_vtt(
            &[placed(0, 0.0, 10.0, text)],
            &[String::new(), String::new()],
        );
        let w0 = ps[0].split_whitespace().count() as f64;
        let cut = vtt_time(10.0 * w0 / 25.0);
        assert!(
            v.contains(&format!("00:00:00.000 --> {cut}\n<v Ada>Ada: one two")),
            "{v}"
        );
        assert!(v.contains(&format!("{cut} --> 00:00:10.400\n")), "{v}");
    }

    #[test]
    fn the_poster_is_early_in_the_first_line() {
        assert_eq!(poster_at(&[]), 2.0);
        assert!((poster_at(&[placed(0, 0.8, 2.0, "hi")]) - 2.0).abs() < 1e-9);
    }
}
