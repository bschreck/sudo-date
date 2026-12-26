//! Implements 5:4:21h, 13:14:5d, 13:14:5h, 13:15:6i: a date's sound in one pass, as `render.dialogue` and `music.bed` make
//! it: every voiced line at its start (resampled to 48 kHz as `perform.speech.resample` does, by FFT), over the
//! date's song looped with a crossfade, levelled to -24 dB and ducked a further 7 dB while anyone speaks, faded in
//! and out; written as mono 16-bit PCM. Which song is the caller's choice (13:14:5h); the song is decoded by
//! `ffmpeg`. `Mix` works the same mix out for any stretch of the date's samples on its own, and `packets` encodes
//! a stretch as AAC packets that follow on from the stretch before, for the sound a voiced date's runs carry
//! (13:15:6i).

use crate::lipsync::Pcm;
use anyhow::{Context, Result, bail};
use rustfft::FftPlanner;
use rustfft::num_complex::Complex;
use std::path::Path;
use std::process::Command;

/// The mix's sample rate (`render.SR`).
pub const SR: u32 = 48000;
/// The song's loudness (RMS) under the date, between lines.
pub const BED_DB: f32 = -24.0;
/// Further down while someone speaks.
pub const DUCK_DB: f32 = -7.0;
/// Seconds of crossfade when a song loops.
pub const XFADE: f64 = 3.0;

/// Band-limited resampling of a whole clip (`perform.speech.resample`: FFT, like `scipy.signal.resample`).
pub fn resample(x: &[f32], sr_in: u32, sr_out: u32) -> Vec<f32> {
    if sr_in == sr_out || x.is_empty() {
        return x.to_vec();
    }
    let n = x.len();
    let n_out = (n as f64 * sr_out as f64 / sr_in as f64).round() as usize;
    if n_out == 0 {
        return vec![];
    }
    let mut planner = FftPlanner::<f64>::new();
    let mut buf: Vec<Complex<f64>> = x.iter().map(|&v| Complex::new(v as f64, 0.0)).collect();
    planner.plan_fft_forward(n).process(&mut buf);
    // numpy's rfft keeps bins 0..=n/2; the new spectrum keeps as many of them as fit
    let half = n_out / 2 + 1;
    let keep = (n / 2 + 1).min(half);
    let mut y = vec![Complex::new(0.0, 0.0); half];
    y[..keep].copy_from_slice(&buf[..keep]);
    if n_out < n && n_out.is_multiple_of(2) {
        y[keep - 1] = Complex::new(y[keep - 1].re, 0.0); // the new Nyquist bin is real
    }
    // irfft: a Hermitian spectrum of n_out bins (the imaginary parts of the DC and Nyquist bins are dropped)
    let mut z = vec![Complex::new(0.0, 0.0); n_out];
    z[0] = Complex::new(y[0].re, 0.0);
    for k in 1..half {
        if 2 * k == n_out {
            z[k] = Complex::new(y[k].re, 0.0);
        } else {
            z[k] = y[k];
            z[n_out - k] = y[k].conj();
        }
    }
    planner.plan_fft_inverse(n_out).process(&mut z);
    // numpy divides the inverse by n_out, and resample then scales by n_out / n
    z.iter().map(|c| (c.re / n as f64) as f32).collect()
}

/// The dialogue: each `(start, line audio)` added at `int(start * SR)` into a mix `seconds + 0.5` long. Returns
/// the mix and the spans that hold speech.
pub fn dialogue(seconds: f64, lines: &[(f64, &Pcm)]) -> (Vec<f32>, Vec<(f64, f64)>) {
    let mut mix = vec![0f32; ((seconds + 0.5) * SR as f64) as usize];
    let mut spans = vec![];
    for (start, pcm) in lines {
        let x = resample(&pcm.float(), pcm.sr, SR);
        let i = (start * SR as f64) as usize;
        if i >= mix.len() {
            continue; // a shortened render ends before this line
        }
        let k = x.len().min(mix.len() - i);
        for j in 0..k {
            mix[i + j] += x[j];
        }
        spans.push((*start, start + k as f64 / SR as f64));
    }
    (mix, spans)
}

fn linspace(a: f32, b: f32, n: usize) -> impl Iterator<Item = f32> {
    let step = if n > 1 { (b - a) / (n - 1) as f32 } else { 0.0 };
    (0..n).map(move |i| {
        if i + 1 == n && n > 1 {
            b
        } else {
            a + step * i as f32
        }
    })
}

/// `music.bed`: the song looped (crossfaded) to `n` samples, levelled to `BED_DB`, ducked by `DUCK_DB` under
/// speech (with a 250 ms glide), with a 1.5 s fade-in and a 2.5 s fade-out.
pub fn bed(song: &[f32], n: usize, sr: u32, speech: &[(f64, f64)]) -> Vec<f32> {
    if song.is_empty() {
        return vec![0.0; n];
    }
    let srf = sr as f64;
    let xf = ((XFADE * srf) as usize).min(song.len() / 2); // shorter than the song, so every loop adds audio
    let mut out = song.to_vec();
    while out.len() < n {
        if xf == 0 {
            out.extend_from_slice(song);
            continue;
        }
        let at = out.len() - xf;
        for (j, r) in linspace(0.0, 1.0, xf).enumerate() {
            out[at + j] = out[at + j] * (1.0 - r) + song[j] * r;
        }
        out.extend_from_slice(&song[xf..]);
    }
    out.truncate(n);
    let rms = (out.iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>() / n.max(1) as f64).sqrt()
        as f32;
    let rms = if rms > 0.0 { rms } else { 1e-6 };
    let g = 10f32.powf(BED_DB / 20.0) / rms;
    out.iter_mut().for_each(|v| *v *= g);
    let mut duck = vec![0f32; n];
    for (s, e) in speech {
        let a = (((s - 0.15).max(0.0)) * srf) as usize;
        let b = ((e + 0.3) * srf) as usize;
        duck[a.min(n)..b.min(n)].iter_mut().for_each(|d| *d = 1.0);
    }
    // np.convolve(duck, ones(k) / k, "same"): a box of k samples ending (k - 1) / 2 after each sample
    let k = (0.25 * srf) as usize;
    if k > 0 {
        let mut pre = vec![0f64; n + 1];
        for i in 0..n {
            pre[i + 1] = pre[i] + duck[i] as f64;
        }
        let c = (k - 1) / 2;
        let smooth: Vec<f32> = (0..n)
            .map(|i| {
                let hi = (i + c + 1).min(n);
                let lo = (i + c + 1).saturating_sub(k).min(n);
                ((pre[hi] - pre[lo]) / k as f64) as f32
            })
            .collect();
        duck = smooth;
    }
    for (v, d) in out.iter_mut().zip(&duck) {
        *v *= 10f32.powf(DUCK_DB * d / 20.0);
    }
    let (fi, fo) = (((1.5 * srf) as usize).min(n), ((2.5 * srf) as usize).min(n));
    for (v, r) in out[..fi].iter_mut().zip(linspace(0.0, 1.0, fi)) {
        *v *= r;
    }
    let from = n - fo;
    for (v, r) in out[from..].iter_mut().zip(linspace(1.0, 0.0, fo)) {
        *v *= r;
    }
    out
}

/// A song file decoded to mono samples at `sr` by `ffmpeg` (`music.decode`).
pub fn decode(path: &Path, sr: u32) -> Result<Vec<f32>> {
    let out = Command::new("ffmpeg")
        .args(["-loglevel", "error", "-i"])
        .arg(path)
        .args(["-f", "s16le", "-ac", "1", "-ar", &sr.to_string(), "-"])
        .output()
        .context("ffmpeg is needed to decode the song")?;
    if !out.status.success() {
        bail!(
            "ffmpeg could not decode {}: {}",
            path.display(),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(out
        .stdout
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| i16::from_le_bytes(*c) as f32 / 32768.0)
        .collect())
}

/// The finished mix as 16-bit samples (`np.clip(mix, -1, 1) * 32767` truncated, as numpy's `astype` does).
pub fn pcm16(mix: &[f32]) -> Vec<i16> {
    mix.iter()
        .map(|v| (v.clamp(-1.0, 1.0) * 32767.0) as i16)
        .collect()
}

/// Writes mono 16-bit PCM at `sr`.
pub fn write_wav(path: &Path, x: &[i16], sr: u32) -> Result<()> {
    let data = (x.len() * 2) as u32;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes()); // PCM
    b.extend_from_slice(&1u16.to_le_bytes()); // mono
    b.extend_from_slice(&sr.to_le_bytes());
    b.extend_from_slice(&(sr * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for v in x {
        b.extend_from_slice(&v.to_le_bytes());
    }
    std::fs::write(path, b).with_context(|| format!("cannot write {}", path.display()))
}

/// 13:15:6i: the mix of `dialogue` and `bed` worked out for any stretch of the date's samples on its own, so a run
/// carries its own sound: the song levelled from the song's own loudness (not the whole bed's), each line's speech
/// where the plan placed it, the duck and its glide from the spans known now, the fade-in over the first 1.5 s and,
/// once the date has ended, the fade-out over the last 2.5 s of the mix but not before `fade_from`.
pub struct Mix {
    song: Vec<f32>,
    gain: f32,
    xf: usize,
    /// Each line's speech: its line number, its first sample and its samples at `SR`.
    speech: Vec<(usize, usize, Vec<f32>)>,
    spans: Vec<(f64, f64)>,
    /// The mix's length once the date has ended (`seconds + 0.5`), and where its fade-out may begin.
    end: Option<(usize, usize)>,
}

impl Mix {
    /// A mix over `song` (mono samples at `SR`; empty for none).
    pub fn new(song: Vec<f32>) -> Mix {
        let n = song.len();
        let rms = (song.iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>() / n.max(1) as f64)
            .sqrt() as f32;
        let rms = if rms > 0.0 { rms } else { 1e-6 };
        Mix {
            xf: ((XFADE * SR as f64) as usize).min(n / 2),
            gain: 10f32.powf(BED_DB / 20.0) / rms,
            song,
            speech: vec![],
            spans: vec![],
            end: None,
        }
    }

    /// Line `i`'s speech starting at `start` s (where `dialogue` puts it); a line already in the mix stays as it is.
    pub fn add_line(&mut self, i: usize, start: f64, pcm: &Pcm) {
        if self.speech.iter().any(|s| s.0 == i) {
            return;
        }
        let x = resample(&pcm.float(), pcm.sr, SR);
        self.spans.push((start, start + x.len() as f64 / SR as f64));
        self.speech.push((i, (start * SR as f64) as usize, x));
    }

    /// The date has ended at `seconds` of video: the mix is `seconds + 0.5` long and fades out over its last 2.5 s,
    /// from sample `fade_from` at the earliest.
    pub fn end_at(&mut self, seconds: f64, fade_from: usize) {
        self.end = Some((((seconds + 0.5) * SR as f64) as usize, fade_from));
    }

    /// The song looped with its crossfade at sample `i`, as `bed` loops it.
    fn song_at(&self, i: usize) -> f32 {
        let (l, xf) = (self.song.len(), self.xf);
        if l == 0 {
            return 0.0;
        }
        if xf == 0 {
            return self.song[i % l];
        }
        let p = l - xf;
        if i < p {
            return self.song[i];
        }
        let j = i % p;
        if j < xf {
            let r = if j + 1 == xf || xf == 1 {
                1.0
            } else {
                j as f32 * (1.0 / (xf - 1) as f32)
            };
            self.song[p + j] * (1.0 - r) + self.song[j] * r
        } else {
            self.song[j]
        }
    }

    /// Samples `a..b` of the date's sound, before `pcm16`: silence before the start and after the end.
    pub fn samples(&self, a: i64, b: i64) -> Vec<f32> {
        let mut out = vec![0f32; (b - a).max(0) as usize];
        let n_end = self.end.map_or(i64::MAX, |e| e.0 as i64);
        let srf = SR as f64;
        for (_, at, x) in &self.speech {
            let (s, e) = (*at as i64, *at as i64 + x.len() as i64);
            for t in s.max(a)..e.min(b).min(n_end) {
                out[(t - a) as usize] += x[(t - s) as usize];
            }
        }
        if self.song.is_empty() {
            return out;
        }
        // the duck: the speech spans widened as `bed` widens them, smoothed by its 250 ms box
        let k = (0.25 * srf) as i64;
        let c = (k - 1) / 2;
        let (ua, ub) = (a + c + 1 - k, b + c);
        let mut u = vec![0u8; (ub - ua).max(0) as usize];
        for (s, e) in &self.spans {
            let lo = (((s - 0.15).max(0.0)) * srf) as i64;
            let hi = (((e + 0.3) * srf) as i64).min(n_end);
            for t in lo.max(ua)..hi.min(ub) {
                u[(t - ua) as usize] = 1;
            }
        }
        let mut pre = vec![0u32; u.len() + 1];
        for (i, v) in u.iter().enumerate() {
            pre[i + 1] = pre[i] + *v as u32;
        }
        let (fi, fo) = ((1.5 * srf) as i64, (2.5 * srf) as i64);
        let fade = self
            .end
            .map(|(n, f)| ((n as i64 - fo).max(f as i64), n as i64));
        for t in a.max(0)..b.min(n_end) {
            let hi = (t + c + 1 - ua) as usize;
            let lo = ((t + c + 1 - k).max(0) - ua) as usize;
            let d = (pre[hi] - pre[lo]) as f32 / k as f32;
            let mut v = self.song_at(t as usize) * self.gain * 10f32.powf(DUCK_DB * d / 20.0);
            if t < fi {
                v *= t as f32 / (fi - 1) as f32;
            }
            if let Some((from, n)) = fade
                && t >= from
            {
                let m = n - from;
                v *= if m > 1 {
                    1.0 - (t - from) as f32 / (m - 1) as f32
                } else {
                    0.0
                };
            }
            out[(t - a) as usize] += v;
        }
        out
    }
}

/// Mono samples at `SR` encoded as AAC-LC at 128 kb/s by `ffmpeg`, as raw packets of 1,024 samples (the ADTS
/// headers taken off), in `dir`. The first packet is the encoder's priming: packet `j` sounds samples from
/// `(j - 1) x 1024` (13:15:6i).
pub fn aac_packets(x: &[f32], dir: &Path) -> Result<Vec<Vec<u8>>> {
    std::fs::create_dir_all(dir)?;
    let (raw, adts) = (dir.join("sound.s16"), dir.join("sound.aac"));
    let b: Vec<u8> = pcm16(x).iter().flat_map(|v| v.to_le_bytes()).collect();
    std::fs::write(&raw, b)?;
    let st = Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-f", "s16le", "-ar"])
        .arg(SR.to_string())
        .args(["-ac", "1", "-i"])
        .arg(&raw)
        .args(["-c:a", "aac", "-b:a", "128k", "-f", "adts"])
        .arg(&adts)
        .status()
        .context("ffmpeg is needed to encode the sound")?;
    if !st.success() {
        bail!("ffmpeg could not encode the sound");
    }
    let b = std::fs::read(&adts)?;
    let _ = std::fs::remove_file(&raw);
    let _ = std::fs::remove_file(&adts);
    let mut out = vec![];
    let mut i = 0;
    while i + 7 <= b.len() {
        if b[i] != 0xFF || b[i + 1] & 0xF0 != 0xF0 {
            bail!("the encoded sound is not ADTS at byte {i}");
        }
        let head = if b[i + 1] & 1 == 1 { 7 } else { 9 };
        let n = (((b[i + 3] & 3) as usize) << 11)
            | ((b[i + 4] as usize) << 3)
            | ((b[i + 5] as usize) >> 5);
        if n < head || i + n > b.len() {
            bail!("a cut ADTS frame at byte {i}");
        }
        out.push(b[i + head..i + n].to_vec());
        i += n;
    }
    Ok(out)
}

/// Samples in a frame of video at 30 fps.
pub const FRAME_SAMPLES: u64 = (SR / 30) as u64;
/// Samples in an AAC packet.
pub const PACKET: u64 = 1024;
/// Samples of the mix encoded either side of a stretch's packets (13:15:6i).
const ROLL: u64 = 2048;

/// 13:15:6i: the first sound packet of a run or fragment that starts at video frame `f`.
pub fn packet_at(f: u64) -> u64 {
    (f * FRAME_SAMPLES).div_ceil(PACKET)
}

/// 13:15:6i: packets `first..last` of the date's sound, each sounding its 1,024 samples, encoded from the mix with
/// 2,048 samples either side and cut back, so the packets of consecutive stretches follow on as one encoder's would.
pub fn packets(mix: &Mix, first: u64, last: u64, dir: &Path) -> Result<Vec<Vec<u8>>> {
    if last <= first {
        return Ok(vec![]);
    }
    let (a, b) = ((first * PACKET) as i64, (last * PACKET) as i64);
    let all = aac_packets(&mix.samples(a - ROLL as i64, b + ROLL as i64), dir)?;
    let skip = 1 + (ROLL / PACKET) as usize;
    let want = (last - first) as usize;
    if all.len() < skip + want {
        bail!(
            "the encoder made {} packets, not {}",
            all.len(),
            skip + want
        );
    }
    Ok(all[skip..skip + want].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 13:15:6i: any stretch of `Mix` is that stretch of the whole, and the whole is `dialogue` over `bed` but for
    /// the song's level, which is set from the song rather than from the whole bed.
    #[test]
    fn a_stretch_of_the_mix_is_the_one_pass_mix_there() {
        let song: Vec<f32> = (0..5 * SR as usize)
            .map(|i| 0.3 * (i as f32 * 0.0123).sin() + 0.1 * (i as f32 * 0.00071).cos())
            .collect();
        let line = |secs: f64| Pcm {
            sr: 24000,
            x: (0..(secs * 24000.0) as usize)
                .map(|i| ((i as f32 * 0.05).sin() * 8000.0) as i16)
                .collect(),
        };
        let lines = [(1.2, line(2.0)), (4.0, line(3.5)), (9.3, line(1.0))];
        let secs = 12.0;
        let mut m = Mix::new(song.clone());
        for (k, (s, p)) in lines.iter().enumerate() {
            m.add_line(k, *s, p);
        }
        m.end_at(secs, 0);
        let refs: Vec<(f64, &Pcm)> = lines.iter().map(|(s, p)| (*s, p)).collect();
        let (speech, spans) = dialogue(secs, &refs);
        let n = speech.len();
        let whole = m.samples(0, n as i64);
        let b = bed(&song, n, SR, &spans);
        let g = whole[SR as usize * 3] - speech[SR as usize * 3];
        let ratio = g / b[SR as usize * 3];
        // (the one-pass bed leaves its last loop's head uncrossfaded; `Mix` loops on as if the date went on)
        let p = song.len() / 2;
        for i in (0..(n - p) / p * p).step_by(97) {
            let want = speech[i] + b[i] * ratio;
            assert!(
                (whole[i] - want).abs() < 1e-4,
                "sample {i}: {} against {want}",
                whole[i]
            );
        }
        for (a, z) in [
            (-500i64, 3000i64),
            (40_000, 41_000),
            (n as i64 - 100, n as i64 + 100),
        ] {
            let part = m.samples(a, z);
            for (j, v) in part.iter().enumerate() {
                let t = a + j as i64;
                let w = if t < 0 || t >= n as i64 {
                    0.0
                } else {
                    whole[t as usize]
                };
                assert!((v - w).abs() < 1e-6, "sample {t}");
            }
        }
    }
}
