//! Implements 13:14:5a, 13:14:6, 13:14:6a, 13:14:6b, 13:14:6c, 13:14:6d, 13:15:6i: frames to video without a picture on disk. One
//! `ffmpeg` a run of frames is fed raw RGB frames on its standard input and writes fragmented-MP4 segments of 2 s
//! (`-f hls -hls_segment_type fmp4`, one closed group of pictures each, 4:2:0) with one `init.mp4`; the final video is
//! the init and the segments joined as they are, muxed with the AAC sound and made faststart (13:14:6c). The codec
//! is `h264_nvenc` where an NVIDIA encoder is present and works, else `libx264 -preset veryfast -crf 20` (13:14:6a,
//! 13:14:10j); `DMA_FILM_CODEC` (`auto`, `libx264` or `h264_nvenc`) can name one.

use anyhow::{Context, Result, anyhow, bail};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::OnceLock;

pub const FPS: u32 = 30;
/// Frames a segment: 2 s, and the group of pictures (13:14:5a).
pub const GOP: u32 = 60;

/// Whether this machine's `ffmpeg` can encode with NVENC: it is built with `h264_nvenc` and a frame goes through
/// it (the NVIDIA driver's encoder library is mounted and a GPU is there). Asked once a process.
pub fn nvenc() -> bool {
    static HAS: OnceLock<bool> = OnceLock::new();
    *HAS.get_or_init(|| {
        Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i"])
            .args([
                "color=size=256x256:rate=30",
                "-frames:v",
                "2",
                "-c:v",
                "h264_nvenc",
            ])
            .args(["-f", "null", "-"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    })
}

/// The codec a date's video is encoded with (13:14:6a): `DMA_FILM_CODEC`, or by default NVENC when it works.
pub fn codec() -> Result<&'static str> {
    match std::env::var("DMA_FILM_CODEC").as_deref() {
        Err(_) | Ok("auto") => Ok(if nvenc() { "h264_nvenc" } else { "libx264" }),
        Ok("libx264") => Ok("libx264"),
        Ok("h264_nvenc") => Ok("h264_nvenc"),
        Ok(o) => bail!("DMA_FILM_CODEC is auto, libx264 or h264_nvenc, not {o:?}"),
    }
}

/// `ffmpeg`'s options for `codec` at today's quality (13:14:6a): x264's CRF 20, and NVENC's constant quality at
/// about the same size and look (13:14:6d: preset p5, CQ 27 with spatial and temporal adaptive quantisation, no
/// lookahead, so a stream's frames are not held back), with no scene cuts so every segment is one closed group of
/// pictures. The same options for every kind of try, so every run of a date writes the same `init.mp4` (13:14:5i).
fn codec_args(codec: &str) -> Vec<&'static str> {
    match codec {
        "h264_nvenc" => vec![
            "-c:v",
            "h264_nvenc",
            "-preset",
            "p5",
            "-tune",
            "hq",
            "-rc",
            "vbr",
            "-cq",
            "27",
            "-b:v",
            "0",
            "-spatial-aq",
            "1",
            "-temporal-aq",
            "1",
            "-no-scenecut",
            "1",
            "-forced-idr",
            "1",
            "-pix_fmt",
            "yuv420p",
        ],
        _ => vec![
            "-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-pix_fmt", "yuv420p",
        ],
    }
}

/// A run of frames being encoded into `dir` (`init.mp4`, `seg_NNNNN.m4s`, `video.m3u8`).
pub struct Encoder {
    child: Child,
    stdin: Option<ChildStdin>,
    pub dir: PathBuf,
    pub frames: u64,
    /// `libx264` or `h264_nvenc`
    pub codec: &'static str,
}

impl Encoder {
    /// `no_b_frames`: a voiced run, whose sound shares the video's timeline without an edit list (13:15:6i).
    pub fn start(dir: &Path, w: usize, h: usize, no_b_frames: bool) -> Result<Encoder> {
        std::fs::create_dir_all(dir)?;
        let codec = codec()?;
        let mut child = Command::new("ffmpeg")
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgb24",
            ])
            .args(["-s", &format!("{w}x{h}"), "-r", &FPS.to_string(), "-i", "-"])
            .args(codec_args(codec))
            .args(if no_b_frames {
                &["-bf", "0"][..]
            } else {
                &[][..]
            })
            .args([
                "-g",
                &GOP.to_string(),
                "-keyint_min",
                &GOP.to_string(),
                "-sc_threshold",
                "0",
            ])
            .args([
                "-f",
                "hls",
                "-hls_time",
                "2",
                "-hls_segment_type",
                "fmp4",
                "-hls_playlist_type",
                "vod",
            ])
            .args([
                "-hls_fmp4_init_filename",
                "init.mp4",
                "-hls_segment_filename",
            ])
            .arg(dir.join("seg_%05d.m4s"))
            .arg(dir.join("video.m3u8"))
            .stdin(Stdio::piped())
            .spawn()
            .context("ffmpeg is needed to encode")?;
        let stdin = child.stdin.take();
        Ok(Encoder {
            child,
            stdin,
            dir: dir.to_path_buf(),
            frames: 0,
            codec,
        })
    }

    pub fn push(&mut self, rgb: &[u8]) -> Result<()> {
        self.stdin
            .as_mut()
            .ok_or_else(|| anyhow!("the encoder is closed"))?
            .write_all(rgb)
            .context("ffmpeg stopped taking frames")?;
        self.frames += 1;
        Ok(())
    }

    /// Ends the run; returns the init and the segments in order.
    pub fn finish(mut self) -> Result<Vec<PathBuf>> {
        drop(self.stdin.take());
        if !self.child.wait()?.success() {
            bail!("ffmpeg failed encoding {}", self.dir.display());
        }
        segments(&self.dir)
    }
}

/// The init and segments a playlist names, in order.
pub fn segments(dir: &Path) -> Result<Vec<PathBuf>> {
    let pl = std::fs::read_to_string(dir.join("video.m3u8"))?;
    let mut out = vec![];
    for l in pl.lines() {
        if let Some(rest) = l.strip_prefix("#EXT-X-MAP:URI=\"") {
            out.push(dir.join(rest.trim_end_matches('"')));
        } else if !l.starts_with('#') && !l.trim().is_empty() {
            out.push(dir.join(l.trim()));
        }
    }
    if out.len() < 2 {
        bail!("{} names no segments", dir.display());
    }
    Ok(out)
}

/// 13:15:6i: the final file of runs that carry their sound: the init and the runs joined and copied, sound and
/// all, into one faststart file, nothing mixed or encoded again.
pub fn join_copy(parts: &[PathBuf], out: &Path) -> Result<()> {
    let tmp = out.with_extension("joined.mp4");
    {
        let mut f = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        for p in parts {
            std::io::copy(&mut std::fs::File::open(p)?, &mut f)?;
        }
        f.flush()?;
    }
    let st = Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-i"])
        .arg(&tmp)
        .args([
            "-map",
            "0:v",
            "-map",
            "0:a",
            "-c",
            "copy",
            "-movflags",
            "+faststart",
        ])
        .arg(out)
        .status()
        .context("ffmpeg is needed to join")?;
    std::fs::remove_file(&tmp).ok();
    if !st.success() {
        bail!("ffmpeg failed joining {}", out.display());
    }
    Ok(())
}

/// The final file: the init and segments joined without re-encoding, the sound as AAC, faststart (13:14:6b).
pub fn join(parts: &[PathBuf], wav: &Path, out: &Path) -> Result<()> {
    let tmp = out.with_extension("video.mp4");
    {
        let mut f = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        for p in parts {
            std::io::copy(&mut std::fs::File::open(p)?, &mut f)?;
        }
        f.flush()?;
    }
    let st = Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-i"])
        .arg(&tmp)
        .arg("-i")
        .arg(wav)
        .args([
            "-map", "0:v", "-map", "1:a", "-c:v", "copy", "-c:a", "aac", "-b:a", "128k",
        ])
        .args(["-movflags", "+faststart", "-shortest"])
        .arg(out)
        .status()
        .context("ffmpeg is needed to join")?;
    std::fs::remove_file(&tmp).ok();
    if !st.success() {
        bail!("ffmpeg failed joining {}", out.display());
    }
    Ok(())
}
