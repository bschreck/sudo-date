//! Implements 5:4:21j, 5:4:19d, 13:14:1c: a speaking mouth from its own line's audio, ported from
//! `dma_studio.date.lipsync` (`shapes`), the stressed syllables of `take2.stresses`, and the moment of each M, B
//! and P from the character times (`perform.voice.bilabial_times`); each checked against what the Python wrote for
//! the same audio (13:14:8d). The audio is a line's 16-bit PCM wav.

use anyhow::{Result, bail};
use rustfft::{FftPlanner, num_complex::Complex};
use std::path::Path;

pub const FPS: f64 = 30.0;
pub const WINDOW: f64 = 0.05;
pub const SILENT_DB: f64 = 24.0;
pub const FLOOR_DB: f64 = -48.0;
pub const RANGE_DB: f64 = 16.0;

/// A line's audio: 16-bit samples and their rate.
#[derive(Clone, Debug)]
pub struct Pcm {
    pub sr: u32,
    pub x: Vec<i16>,
}

impl Pcm {
    /// Reads a mono 16-bit PCM wav (the studio's dialogue format, 5:4:19a).
    pub fn read(p: &Path) -> Result<Pcm> {
        let b = std::fs::read(p)?;
        if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
            bail!("{} is not a wav", p.display());
        }
        let (mut i, mut sr, mut fmt_ok) = (12usize, 0u32, false);
        while i + 8 <= b.len() {
            let id = &b[i..i + 4];
            let n = u32::from_le_bytes(b[i + 4..i + 8].try_into().unwrap()) as usize;
            let body = &b[i + 8..(i + 8 + n).min(b.len())];
            if id == b"fmt " {
                let (fmt, ch, bits) = (
                    u16::from_le_bytes([body[0], body[1]]),
                    u16::from_le_bytes([body[2], body[3]]),
                    u16::from_le_bytes([body[14], body[15]]),
                );
                sr = u32::from_le_bytes(body[4..8].try_into().unwrap());
                fmt_ok = fmt == 1 && ch == 1 && bits == 16;
            } else if id == b"data" {
                if !fmt_ok {
                    bail!("{} is not mono 16-bit PCM", p.display());
                }
                let x = body
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| i16::from_le_bytes([c[0], c[1]]))
                    .collect();
                return Ok(Pcm { sr, x });
            }
            i += 8 + n + (n & 1);
        }
        bail!("{} has no data", p.display())
    }

    /// Samples in -1..1, as `perform.speech.read_wav` gives them (f32, divided by 32768).
    pub fn float(&self) -> Vec<f32> {
        self.x.iter().map(|&v| v as f32 / 32768.0).collect()
    }
}

/// dBFS around each of `n` frame moments i/fps (a 50 ms window centred on it).
pub fn levels(x: &[f32], sr: u32, n: usize, fps: f64) -> Vec<f64> {
    let h = (WINDOW * sr as f64 / 2.0) as i64;
    (0..n)
        .map(|i| {
            let c = (i as f64 * sr as f64 / fps).round_ties_even() as i64;
            let (a, b) = (
                (c - h).max(0) as usize,
                ((c + h).max(0) as usize).min(x.len()),
            );
            if a >= b {
                return -120.0;
            }
            let ms = x[a..b]
                .iter()
                .map(|&v| (v as f64) * (v as f64))
                .sum::<f64>()
                / (b - a) as f64;
            20.0 * (ms.sqrt() + 1e-9).log10()
        })
        .collect()
}

/// numpy's default (linear) percentile.
pub fn percentile(v: &[f64], q: f64) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    let pos = (s.len() - 1) as f64 * q / 100.0;
    let lo = pos.floor() as usize;
    let hi = (lo + 1).min(s.len() - 1);
    let (a, b, t) = (s[lo], s[hi], pos - lo as f64);
    if t >= 0.5 {
        b - (b - a) * (1.0 - t)
    } else {
        a + (b - a) * t
    }
}

/// 0 shut .. 1 wide, relative to the line's own loud level.
pub fn openness(db: &[f64]) -> Vec<f64> {
    if db.is_empty() {
        return vec![];
    }
    let loud = percentile(db, 95.0);
    let shut = (loud - SILENT_DB).max(FLOOR_DB);
    db.iter()
        .map(|d| ((d - shut) / RANGE_DB).clamp(0.0, 1.0))
        .collect()
}

/// A character and its time span in the line.
pub type CharTime = (char, f64, f64);

/// Letters spread evenly over each word's time, for a line with word times only.
pub fn chars_from_words(words: &[(String, f64, f64)]) -> Vec<CharTime> {
    let mut out = Vec::new();
    for (w, s, e) in words {
        let cs: Vec<char> = w.chars().collect();
        let k = cs.len().max(1) as f64;
        for (j, c) in cs.iter().enumerate() {
            out.push((
                *c,
                s + (e - s) * j as f64 / k,
                s + (e - s) * (j + 1) as f64 / k,
            ));
        }
    }
    out
}

fn char_at(chars: &[CharTime], t: f64) -> Option<char> {
    chars
        .iter()
        .find(|(c, s, e)| s - 0.02 <= t && t <= e + 0.02 && c.is_alphabetic())
        .map(|c| c.0)
}

/// One viseme letter a frame of the line (frame i at `start + i/fps`), from its audio.
pub fn shapes(
    x: &[f32],
    sr: u32,
    chars: &[CharTime],
    bilabials: &[f64],
    start: f64,
) -> Vec<(f64, char)> {
    let n = (x.len() as f64 / sr as f64 * FPS).ceil() as usize;
    let op = openness(&levels(x, sr, n, FPS));
    let voiced: Vec<usize> = (0..n).filter(|&i| op[i] > 0.0).collect();
    let (first, last) = match (voiced.first(), voiced.last()) {
        (Some(&a), Some(&b)) => (a as i64, b as i64),
        _ => (n as i64, -1),
    };
    let mut out: Vec<(f64, char)> = (0..n)
        .map(|i| {
            let (t, o) = (i as f64 / FPS, op[i]);
            let c = char_at(chars, t);
            let s = if bilabials.iter().any(|b| (t - b).abs() <= 0.5 / FPS + 1e-6) {
                'A'
            } else if o <= 0.0 {
                if first < i as i64 && (i as i64) < last {
                    'A'
                } else {
                    'X'
                }
            } else if matches!(c, Some('f' | 'v' | 'F' | 'V')) && o < 0.7 {
                'G'
            } else if matches!(c, Some('o' | 'u' | 'w' | 'O' | 'U' | 'W')) {
                if o > 0.5 { 'E' } else { 'F' }
            } else if o > 0.62 {
                'D'
            } else if o > 0.32 {
                'C'
            } else {
                'B'
            };
            (start + t, s)
        })
        .collect();
    for i in 1..out.len().saturating_sub(1) {
        let (p, c, q) = (out[i - 1].1, out[i].1, out[i + 1].1);
        if c != p && c != q && c != 'A' && c != 'X' {
            out[i].1 = if p != 'A' && p != 'X' { p } else { q };
        }
    }
    out
}

/// scipy's `gaussian_filter1d(v, sigma)` (truncate 4, mode reflect).
pub fn gaussian1d(v: &[f64], sigma: f64) -> Vec<f64> {
    let r = (4.0 * sigma + 0.5) as i64;
    let mut w: Vec<f64> = (-r..=r)
        .map(|x| (-0.5 * (x * x) as f64 / (sigma * sigma)).exp())
        .collect();
    let s: f64 = w.iter().sum();
    w.iter_mut().for_each(|x| *x /= s);
    let n = v.len() as i64;
    let at = |mut i: i64| -> f64 {
        // reflect: d c b a | a b c d | d c b a
        let p = 2 * n;
        i = i.rem_euclid(p);
        if i >= n {
            i = p - 1 - i
        }
        v[i as usize]
    };
    (0..n)
        .map(|i| (-r..=r).map(|k| w[(k + r) as usize] * at(i + k)).sum())
        .collect()
}

fn median(v: &[f64]) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    let n = s.len();
    if n % 2 == 1 {
        s[n / 2]
    } else {
        (s[n / 2 - 1] + s[n / 2]) / 2.0
    }
}

/// Times of stressed syllables (`take2.stresses`): peaks of the smoothed loudness that stand well above the
/// line's median, at least 0.32 s apart, offset by `start`.
pub fn stresses(pcm: &Pcm, start: f64) -> Vec<f64> {
    let hop = (pcm.sr / 100) as usize;
    let m = hop * 4;
    let n = pcm.x.len();
    if n == 0 {
        return vec![];
    }
    // x as float32 squared in float32 (as numpy does), then the 'same' moving mean of width m
    let x2: Vec<f64> = pcm
        .x
        .iter()
        .map(|&v| {
            let f = v as f32;
            (f * f) as f64
        })
        .collect();
    let mut pre = vec![0.0f64; n + 1];
    for i in 0..n {
        pre[i + 1] = pre[i] + x2[i];
    }
    let off = (m - 1) / 2;
    let env: Vec<f64> = (0..n)
        .step_by(hop)
        .map(|i| {
            let k = i + off; // full-convolution index
            let lo = (k + 1).saturating_sub(m);
            let hi = k.min(n - 1);
            let s = if lo <= hi { pre[hi + 1] - pre[lo] } else { 0.0 };
            (s / m as f64).max(0.0).sqrt()
        })
        .collect();
    let env = gaussian1d(&env, 4.0);
    let mx = env.iter().cloned().fold(f64::MIN, f64::max);
    let loud: Vec<f64> = env.iter().cloned().filter(|&e| e > mx * 0.05).collect();
    if loud.is_empty() {
        return vec![];
    }
    let med = median(&loud);
    let mut out: Vec<f64> = Vec::new();
    for i in 1..env.len().saturating_sub(1) {
        if env[i] >= env[i - 1] && env[i] > env[i + 1] && env[i] > 1.6 * med {
            let t = i as f64 / 100.0;
            if out.last().is_none_or(|l| t - l > 0.32) {
                out.push(t);
            }
        }
    }
    out.into_iter().map(|t| start + t).collect()
}

fn frames(x: &[f64], size: usize, hop: usize) -> usize {
    if x.len() < size {
        0
    } else {
        1 + (x.len() - size) / hop
    }
}

fn padded(x: &[f32], half: usize) -> Vec<f64> {
    let mut v = vec![0.0; x.len() + 2 * half];
    for (i, s) in x.iter().enumerate() {
        v[half + i] = *s as f64;
    }
    v
}

/// Frame times and energy (dB) between `lo` and `hi` Hz: 25 ms Hann frames every 5 ms (`voice.band_energy_db`).
pub fn band_energy_db(x: &[f32], sr: u32, bands: &[(f64, f64)]) -> (Vec<f64>, Vec<Vec<f64>>) {
    let size = (sr as f64 * 0.025) as usize;
    let h = (sr as f64 * 0.005) as usize;
    let xp = padded(x, size / 2);
    let n = frames(&xp, size, h);
    let hann: Vec<f64> = (0..size)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (size - 1) as f64).cos())
        .collect();
    let fft = FftPlanner::<f64>::new().plan_fft_forward(size);
    let mut buf = vec![Complex::new(0.0, 0.0); size];
    let sel: Vec<Vec<usize>> = bands
        .iter()
        .map(|&(lo, hi)| {
            (0..=size / 2)
                .filter(|&k| {
                    let f = k as f64 * sr as f64 / size as f64;
                    f >= lo && f < hi
                })
                .collect()
        })
        .collect();
    let mut out = vec![Vec::with_capacity(n); bands.len()];
    for f in 0..n {
        for i in 0..size {
            buf[i] = Complex::new(xp[f * h + i] * hann[i], 0.0);
        }
        fft.process(&mut buf);
        for (b, ks) in sel.iter().enumerate() {
            let e: f64 = ks.iter().map(|&k| buf[k].norm_sqr()).sum();
            out[b].push(10.0 * (e + 1e-12).log10());
        }
    }
    ((0..n).map(|k| k as f64 * 0.005).collect(), out)
}

/// 10 ms frames whose 30 ms RMS is within `floor_db` of the loudest frame's (`voice._active`).
fn active(x: &[f32], sr: u32, floor_db: f64) -> Vec<bool> {
    let (hop, size) = ((sr as f64 * 0.01) as usize, (sr as f64 * 0.03) as usize);
    let xp = padded(x, size / 2);
    let n = frames(&xp, size, hop);
    let db: Vec<f64> = (0..n)
        .map(|f| {
            10.0 * (xp[f * hop..f * hop + size]
                .iter()
                .map(|v| v * v)
                .sum::<f64>()
                / size as f64
                + 1e-12)
                .log10()
        })
        .collect();
    let mx = db.iter().cloned().fold(f64::MIN, f64::max);
    db.iter().map(|d| *d > mx - floor_db).collect()
}

/// Each M, B or P of `text` as (word index, word, letter, place in the word 0..1), skipping silent ones (the b of
/// a final -mb, a p of ph).
pub fn bilabial_letters(text: &str) -> Vec<(usize, String, char, f64)> {
    let mut words: Vec<String> = Vec::new();
    let mut cur = String::new();
    for c in text.chars() {
        if c.is_ascii_alphabetic() || c == '\'' {
            cur.push(c);
        } else if !cur.is_empty() {
            words.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    let mut out = Vec::new();
    for (wi, w) in words.iter().enumerate() {
        let lw: Vec<char> = w.to_lowercase().chars().collect();
        let mut i = 0;
        while i < lw.len() {
            let c = lw[i];
            if !matches!(c, 'm' | 'b' | 'p') {
                i += 1;
                continue;
            }
            let mut j = i;
            while j < lw.len() && lw[j] == c {
                j += 1;
            }
            let silent_b = c == 'b' && i > 0 && lw[i - 1] == 'm' && j == lw.len();
            let ph = c == 'p' && lw.get(j) == Some(&'h');
            if !silent_b && !ph {
                out.push((wi, w.clone(), c, (i as f64 + 0.5) / lw.len().max(1) as f64));
            }
            i = j;
        }
    }
    out
}

fn round2(v: f64) -> f64 {
    format!("{v:.2}").parse().unwrap()
}

/// The moment of each M, B and P (s) from word times and the audio (`voice.bilabial_times`, 5:4:19d).
pub fn bilabial_times(
    x: &[f32],
    sr: u32,
    text: &str,
    words: &[(String, f64, f64)],
    pull: f64,
) -> Vec<(f64, String)> {
    let (t, e) = band_energy_db(x, sr, &[(1000.0, 8000.0), (50.0, 400.0)]);
    let (hf, lf) = (&e[0], &e[1]);
    let on = active(x, sr, 35.0);
    let letters: Vec<_> = bilabial_letters(text)
        .into_iter()
        .filter(|b| b.0 < words.len())
        .collect();
    let mut spans = std::collections::HashMap::new();
    for wi in letters.iter().map(|b| b.0) {
        if spans.contains_key(&wi) {
            continue;
        }
        let (_, mut s, mut e) = words[wi].clone();
        let (a0, b0) = ((s * 100.0) as i64, (e * 100.0) as i64 + 1);
        let seg: Vec<bool> = (a0.max(0)..b0.max(0))
            .filter_map(|k| on.get(k as usize).copied())
            .collect();
        let act: Vec<usize> = (0..seg.len()).filter(|&k| seg[k]).collect();
        if let (Some(&a), Some(&l)) = (act.first(), act.last()) {
            let mut b = l + 1;
            let inner = &seg[a..b];
            if let Some(q) =
                (0..inner.len().saturating_sub(5)).find(|&k| inner[k..k + 6].iter().all(|v| !v))
            {
                b = a + q;
            }
            let s0 = s;
            s = s0 + a as f64 * 0.01;
            e = s0 + b as f64 * 0.01;
        }
        spans.insert(wi, (s, e));
    }
    let guesses: Vec<f64> = letters
        .iter()
        .map(|(wi, _, _, pos)| {
            let (s, e) = spans[wi];
            s + pos * (e - s)
        })
        .collect();
    let mut out = Vec::new();
    for (k, (wi, w, letter, pos)) in letters.iter().enumerate() {
        let (s, e) = spans[wi];
        let guess = guesses[k];
        let mut lo = if k > 0 && letters[k - 1].0 == *wi {
            (guesses[k - 1] + guess) / 2.0
        } else {
            s - 0.06
        };
        let mut hi = if k + 1 < letters.len() && letters[k + 1].0 == *wi {
            (guess + guesses[k + 1]) / 2.0
        } else {
            e + 0.06
        };
        if *pos < 0.2 {
            hi = hi.min(s + 0.08);
        } else if *pos > 0.8 {
            lo = lo.max(e - 0.15);
        }
        let label = format!("{letter} {}", w.to_lowercase());
        let mut best: Option<(f64, f64)> = None;
        for i in 0..t.len() {
            if t[i] >= lo && t[i] <= hi {
                let ev = if *letter == 'p' { hf[i] } else { hf[i] - lf[i] };
                let score = ev + pull * (t[i] - guess).abs() / (e - s).max(0.05);
                if best.is_none_or(|b| score < b.0) {
                    best = Some((score, t[i]));
                }
            }
        }
        out.push((round2(best.map_or(guess, |b| b.1)), label));
    }
    out
}
