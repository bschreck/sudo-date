//! Implements 13:14:1h, 5:4:21i, 13:9:1d, 13:14:1c, 5:4:21c, 13:4:2a: a date's speech, ported from
//! `dma_studio.providers.elevenlabs` (`dialogue`, `speak`, `spoken_chars`, `words_from_alignment`, `decode`),
//! `dma_studio.date.prep` (`voiced`, `chunks`, `silences`, `split_dialogue`, `speak`, `voice_lines`,
//! `caption_seconds`), `converse.display` and `checkpoint.digest`. A stretch of consecutive lines is voiced as one
//! Text to Dialogue recording, sent only `inputs`, `model_id` and `settings` (5:4:21i), and cut back into lines in
//! the pauses between turns; a stretch that fails is voiced line by line, and a chosen voice the provider refuses
//! hands its slot to the cast voice for the rest of the date, logged `VOICE MISSING` (13:9:1d). Every response is
//! kept exactly as it came under `dlg-<key>.json` or `tts-<key>.json`, the key being the Python digest of the same
//! parts, so speech paid for once (by either worker) is found again and never bought twice. Nothing is ledgered.

use crate::lipsync::{self, CharTime, Pcm};
use crate::plan::{self, SLOTS};
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Duration;

pub const MODEL: &str = "eleven_v3";
pub const MAX_CHARS: usize = 1800;
/// The cast ElevenLabs voices of slot 0 (Ada, "Jessica") and slot 1 (Bram, "George"), as in
/// `studio/dates/personas/{ada,bram}.toml` `elevenlabs_voice_id`.
pub const CAST_VOICES: [&str; 2] = ["cgSgspJ2msm6clMCkdW9", "JBFqnCBsd6RMkjVDRZzb"];
pub const SR: u32 = 48000;
pub const DIALOGUE_URL: &str = "https://api.elevenlabs.io/v1/text-to-dialogue/with-timestamps";
pub const SPEAK_URL: &str =
    "https://api.elevenlabs.io/v1/text-to-speech/{voice_id}/with-timestamps";
pub const OUTPUT_FORMAT: &str = "mp3_44100_128";
pub const STABILITY: f64 = 0.5;
/// The fields Text to Dialogue is sent; on `eleven_v3` it refuses every continuity field with a 400 (5:4:21i).
pub const DIALOGUE_FIELDS: [&str; 3] = ["inputs", "model_id", "settings"];

/// s of a dialogue's silence kept before and after a line's sound.
pub const LINE_PAD: f64 = 0.06;
/// dBFS of 10 ms under which a dialogue is silent.
pub const SILENCE_DB: f64 = -50.0;
/// s around a segment boundary searched for the pause between turns.
pub const TURN_SEARCH: (f64, f64) = (-0.3, 1.0);
/// The pause is expected this long after a segment boundary (the voice runs on past its last character).
pub const RUN_ON: f64 = 0.15;
/// The captioned video's speaking rate (13:4:2a).
pub const WORDS_PER_SECOND: f64 = 2.6;
/// `voice.bilabial_times`' default pull (dB per word length).
pub const PULL: f64 = 30.0;

/// tone -> the v3 audio tag a line opens with when it opens with no tag of its own (`prep.TONE_TAG`); kept in
/// `dma-proto` so the server measures a line as this worker voices it (13:14:5m).
pub use dma_proto::film::TONE_TAG;

/// One transcript line as the claim gives it.
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
pub struct Turn {
    pub say: String,
    #[serde(default)]
    pub tone: String,
    #[serde(default)]
    pub action: String,
    pub slot: usize,
}

/// Python's `round(v, places)`.
fn round_to(v: f64, places: usize) -> f64 {
    format!("{v:.places$}").parse().unwrap_or(v)
}

/// The words alone, tags removed (`converse.display`).
pub fn display(s: &str) -> String {
    let cs: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < cs.len() {
        if cs[i] == '['
            && let Some(j) = cs[i + 1..].iter().position(|&c| c == ']')
        {
            out.push(' ');
            i += j + 2;
            continue;
        }
        out.push(cs[i]);
        i += 1;
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The line as sent to ElevenLabs: its own text, opened by its tone's audio tag unless it opens with a tag.
pub fn voiced(t: &Turn) -> String {
    dma_proto::film::voiced_text(&t.say, &t.tone)
}

/// Runs of consecutive line numbers of at most `max_chars` characters each (lines given as (index, length)); a
/// line too long for any stretch stands alone (`prep.chunks`).
pub fn chunks(lines: &[(usize, usize)], max_chars: usize) -> Vec<Vec<usize>> {
    let mut out: Vec<Vec<usize>> = vec![];
    let mut size = 0;
    for &(i, n) in lines {
        match out.last_mut() {
            Some(last)
                if i > 0
                    && *last.last().unwrap() == i - 1
                    && size + n <= max_chars
                    && n <= max_chars =>
            {
                last.push(i);
                size += n;
            }
            _ => {
                out.push(vec![i]);
                size = n;
            }
        }
    }
    out
}

/// Python's `json.dumps(v, sort_keys=True)` (default separators, `ensure_ascii`).
pub fn py_json(v: &Value) -> String {
    let mut s = String::new();
    write_py(v, &mut s);
    s
}

fn write_py(v: &Value, s: &mut String) {
    match v {
        Value::Null => s.push_str("null"),
        Value::Bool(b) => s.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() => s.push_str(&py_float(f)),
            _ => s.push_str(&n.to_string()),
        },
        Value::String(t) => py_str(t, s),
        Value::Array(a) => {
            s.push('[');
            for (k, x) in a.iter().enumerate() {
                if k > 0 {
                    s.push_str(", ");
                }
                write_py(x, s);
            }
            s.push(']');
        }
        Value::Object(o) => {
            let mut keys: Vec<&String> = o.keys().collect();
            keys.sort();
            s.push('{');
            for (k, key) in keys.into_iter().enumerate() {
                if k > 0 {
                    s.push_str(", ");
                }
                py_str(key, s);
                s.push_str(": ");
                write_py(&o[key], s);
            }
            s.push('}');
        }
    }
}

/// Python's float repr (shortest round trip, exponent past 1e16 or under 1e-4).
fn py_float(f: f64) -> String {
    if f.is_nan() {
        return "NaN".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    let a = f.abs();
    if a != 0.0 && !(1e-4..1e16).contains(&a) {
        let e = format!("{f:e}"); // e.g. 1e16, 1.5e-5
        let (m, x) = e.split_once('e').unwrap();
        let x: i32 = x.parse().unwrap();
        return format!("{m}e{}{:02}", if x < 0 { '-' } else { '+' }, x.abs());
    }
    let r = format!("{f:?}");
    if r.contains('.') { r } else { format!("{r}.0") }
}

fn py_str(t: &str, s: &mut String) {
    s.push('"');
    for c in t.chars() {
        match c {
            '"' => s.push_str("\\\""),
            '\\' => s.push_str("\\\\"),
            '\n' => s.push_str("\\n"),
            '\r' => s.push_str("\\r"),
            '\t' => s.push_str("\\t"),
            '\u{8}' => s.push_str("\\b"),
            '\u{c}' => s.push_str("\\f"),
            ' '..='~' => s.push(c),
            _ => {
                let mut b = [0u16; 2];
                for u in c.encode_utf16(&mut b) {
                    s.push_str(&format!("\\u{u:04x}"));
                }
            }
        }
    }
    s.push('"');
}

/// `checkpoint.digest(*parts)`: SHA-256 of Python's `json.dumps(parts, sort_keys=True)`, 16 hex digits.
pub fn digest(parts: &Value) -> String {
    let h = Sha256::digest(py_json(parts).as_bytes());
    h.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Where a stretch's Text to Dialogue response is kept: `dlg-<digest("dialogue", model, inputs, None)>.json`.
pub fn dialogue_name(inputs: &[(String, String)]) -> String {
    let ins: Vec<Value> = inputs.iter().map(|(t, v)| json!([t, v])).collect();
    format!(
        "dlg-{}.json",
        digest(&json!(["dialogue", MODEL, ins, null]))
    )
}

/// Where a line voiced alone is kept: `tts-<digest("speak", model, text, voice)>.json`.
pub fn speak_name(text: &str, voice: &str) -> String {
    format!("tts-{}.json", digest(&json!(["speak", MODEL, text, voice])))
}

/// An HTTP answer.
#[derive(Clone, Debug, Default)]
pub struct Reply {
    pub status: u16,
    pub request_id: Option<String>,
    pub character_cost: Option<u64>,
    pub body: Vec<u8>,
}

/// POSTs JSON with an `xi-api-key`; a fake stands in for it in tests.
pub trait Http: Send + Sync {
    fn post(&self, url: &str, api_key: &str, body: &Value) -> Result<Reply>;
}

/// `ureq` over rustls, 300 s for a whole call.
pub struct Ureq;

impl Http for Ureq {
    fn post(&self, url: &str, api_key: &str, body: &Value) -> Result<Reply> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(300)))
            .http_status_as_error(false)
            .build()
            .into();
        let mut r = agent
            .post(url)
            .header("xi-api-key", api_key)
            .header("content-type", "application/json")
            .send(serde_json::to_vec(body)?.as_slice())
            .with_context(|| format!("POST {}", url.split('?').next().unwrap_or(url)))?;
        let hdr = |k: &str| {
            r.headers()
                .get(k)
                .and_then(|v| v.to_str().ok())
                .map(String::from)
        };
        let request_id = hdr("request-id");
        let character_cost = hdr("character-cost").and_then(|v| v.trim().parse().ok());
        let body = r.body_mut().with_config().limit(512 << 20).read_to_vec()?;
        Ok(Reply {
            status: r.status().as_u16(),
            request_id,
            character_cost,
            body,
        })
    }
}

/// The provider answered with an error status (`RuntimeError` in Python): a refused voice, a bad request.
#[derive(Debug)]
pub struct StatusError {
    pub status: u16,
    pub what: &'static str,
    pub body: String,
}

impl std::fmt::Display for StatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} HTTP {}: {}", self.what, self.status, self.body)
    }
}

impl std::error::Error for StatusError {}

/// ElevenLabs with the human's own key (5:4:21c).
pub struct ElevenLabs {
    pub key: String,
    pub http: Box<dyn Http>,
    pub dialogue_url: String,
    /// With `{voice_id}`.
    pub speak_url: String,
}

impl ElevenLabs {
    pub fn new(key: String) -> Self {
        ElevenLabs {
            key,
            http: Box::new(Ureq),
            dialogue_url: DIALOGUE_URL.into(),
            speak_url: SPEAK_URL.into(),
        }
    }

    /// From `ELEVENLABS_API_KEY`, when set.
    pub fn from_env() -> Option<Self> {
        std::env::var("ELEVENLABS_API_KEY")
            .ok()
            .filter(|k| !k.trim().is_empty())
            .map(|k| ElevenLabs::new(k.trim().to_string()))
    }

    fn call(&self, url: &str, body: &Value, what: &'static str) -> Result<(Reply, Value)> {
        let url = format!("{url}?output_format={OUTPUT_FORMAT}");
        let r = self.http.post(&url, &self.key, body)?;
        if r.status >= 300 {
            let text: String = String::from_utf8_lossy(&r.body).chars().take(300).collect();
            return Err(StatusError {
                status: r.status,
                what,
                body: text,
            }
            .into());
        }
        let d: Value = serde_json::from_slice(&r.body)
            .with_context(|| format!("{what}: the response is not JSON"))?;
        if !d.is_object() {
            bail!("{what}: the response is not a JSON object");
        }
        Ok((r, d))
    }

    /// A stretch of conversation, `inputs` of (text, voice id), voiced as one recording (5:4:21i): the response
    /// as sent (`audio_base64`, `alignment`, `voice_segments`) with `request_id` and `billed` added.
    pub fn dialogue(&self, inputs: &[(String, String)]) -> Result<Value> {
        let body = json!({
            "inputs": inputs.iter().map(|(t, v)| json!({"text": t, "voice_id": v})).collect::<Vec<_>>(),
            "model_id": MODEL,
            "settings": {"stability": STABILITY},
        });
        let (r, mut d) = self.call(&self.dialogue_url, &body, "ElevenLabs dialogue")?;
        d["request_id"] = r.request_id.map_or(Value::Null, Value::from);
        d["billed"] = json!(
            r.character_cost
                .unwrap_or_else(|| inputs.iter().map(|(t, _)| t.chars().count() as u64).sum())
        );
        Ok(d)
    }

    /// One line (`/v1/text-to-speech/{voice}/with-timestamps`): the response as sent with `billed` added.
    pub fn speak(&self, text: &str, voice: &str) -> Result<Value> {
        let body =
            json!({"text": text, "model_id": MODEL, "voice_settings": {"stability": STABILITY}});
        let url = self.speak_url.replace("{voice_id}", voice);
        let (r, mut d) = self.call(&url, &body, "ElevenLabs")?;
        d["billed"] = json!(r.character_cost.unwrap_or(text.chars().count() as u64));
        Ok(d)
    }
}

/// Where responses are kept and found: the film worker backs this with links to the bucket.
pub trait SpeechStore {
    fn get(&mut self, name: &str) -> Option<Value>;
    fn put(&mut self, name: &str, v: &Value) -> Result<()>;
}

/// Compressed audio as mono samples at `sr`, by `ffmpeg` (`elevenlabs.decode`).
pub fn decode(audio: &[u8], sr: u32) -> Result<Vec<f32>> {
    let mut child = Command::new("ffmpeg")
        .args([
            "-loglevel",
            "error",
            "-i",
            "pipe:0",
            "-f",
            "s16le",
            "-ac",
            "1",
            "-ar",
        ])
        .arg(sr.to_string())
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("ffmpeg is needed to decode speech")?;
    let mut stdin = child.stdin.take().unwrap();
    let data = audio.to_vec();
    let writer = std::thread::spawn(move || {
        // ffmpeg may stop reading early on bad input; its own error says why
        let _ = stdin.write_all(&data);
    });
    let out = child.wait_with_output()?;
    let _ = writer.join();
    if !out.status.success() {
        bail!(
            "ffmpeg could not decode the speech: {}",
            String::from_utf8_lossy(&out.stderr).trim()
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

/// A response's alignment (`alignment`, else `normalized_alignment`) as (character, start, end).
fn alignment(d: &Value) -> Result<Vec<(char, f64, f64)>> {
    let al = [&d["alignment"], &d["normalized_alignment"]]
        .into_iter()
        .find(|a| a.as_object().is_some_and(|o| !o.is_empty()))
        .ok_or_else(|| anyhow!("no alignment"))?;
    let list = |k: &str| {
        al[k]
            .as_array()
            .ok_or_else(|| anyhow!("alignment has no {k}"))
    };
    let (cs, st, en) = (
        list("characters")?,
        list("character_start_times_seconds")?,
        list("character_end_times_seconds")?,
    );
    let mut out = vec![];
    for ((c, a), b) in cs.iter().zip(st).zip(en) {
        let c = c
            .as_str()
            .ok_or_else(|| anyhow!("a character is not text"))?;
        let (a, b) = (
            a.as_f64()
                .ok_or_else(|| anyhow!("a time is not a number"))?,
            b.as_f64()
                .ok_or_else(|| anyhow!("a time is not a number"))?,
        );
        out.extend(c.chars().map(|c| (c, a, b)));
    }
    Ok(out)
}

/// The characters outside audio tags, with times measured from `t0` (`elevenlabs.spoken_chars`).
pub fn spoken_chars(al: &[(char, f64, f64)], t0: f64) -> Vec<CharTime> {
    let mut out = vec![];
    let mut depth = 0usize;
    for &(c, a, b) in al {
        if c == '[' {
            depth += 1;
        } else if c == ']' {
            depth = depth.saturating_sub(1);
        } else if depth == 0 {
            out.push((c, round_to(a - t0, 4), round_to(b - t0, 4)));
        }
    }
    out
}

/// The spoken text (tags removed) and its words `[A-Za-z']+` with start and end times
/// (`elevenlabs.words_from_alignment`).
pub fn words_from_alignment(al: &[(char, f64, f64)]) -> (String, Vec<(String, f64, f64)>) {
    let mut keep: Vec<(char, f64, f64)> = vec![];
    let mut depth = 0usize;
    for &(c, a, b) in al {
        if c == '[' {
            depth += 1;
        } else if c == ']' {
            depth = depth.saturating_sub(1);
        } else if depth == 0 {
            keep.push((c, a, b));
        }
    }
    let is_w = |c: char| c.is_ascii_alphabetic() || c == '\'';
    let mut words = vec![];
    let mut k = 0;
    while k < keep.len() {
        if !is_w(keep[k].0) {
            k += 1;
            continue;
        }
        let s = k;
        while k < keep.len() && is_w(keep[k].0) {
            k += 1;
        }
        words.push((
            keep[s..k].iter().map(|c| c.0).collect(),
            keep[s].1,
            keep[k - 1].2,
        ));
    }
    let text: String = keep.iter().map(|c| c.0).collect();
    (text.split_whitespace().collect::<Vec<_>>().join(" "), words)
}

/// Runs of at least `min_s` of 10 ms frames under SILENCE_DB, as (start, end) seconds (`prep.silences`).
pub fn silences(x: &[f32], sr: u32, min_s: f64) -> Vec<(f64, f64)> {
    let hop = (sr / 100) as usize;
    let n = x.len().checked_div(hop).unwrap_or(0);
    let mut quiet: Vec<bool> = (0..n)
        .map(|i| {
            let f = &x[i * hop..(i + 1) * hop];
            let ms = f.iter().map(|&v| (v as f64) * (v as f64)).sum::<f64>() / hop as f64;
            20.0 * (ms.sqrt() + 1e-9).log10() < SILENCE_DB
        })
        .collect();
    quiet.push(false);
    let (mut out, mut s) = (vec![], None);
    for (i, &q) in quiet.iter().enumerate() {
        match s {
            None if q => s = Some(i),
            Some(a) if !q => {
                if (i - a) as f64 / 100.0 >= min_s {
                    out.push((a as f64 / 100.0, i as f64 / 100.0));
                }
                s = None;
            }
            _ => {}
        }
    }
    out
}

/// One line cut from a dialogue (5:4:21i).
#[derive(Clone, Debug)]
pub struct Part {
    pub x: Vec<f32>,
    pub spoken: String,
    pub words: Vec<(String, f64, f64)>,
    pub chars: Vec<CharTime>,
    pub gap_before: Option<f64>,
}

/// A dialogue response as its `n` lines, `x` being its audio decoded at `sr` (`prep.split_dialogue`): each turn is
/// cut in the silence nearest after its segment boundary, a line keeps LINE_PAD of silence either side of its
/// sound, the rest of the pause is the next line's `gap_before`, and its words and characters keep the
/// alignment's times measured from the cut. Errors for a response that does not match its lines one to one.
pub fn split_dialogue(d: &Value, n: usize, sr: u32, x: &[f32]) -> Result<Vec<Part>> {
    let mut segs: Vec<&Value> = d["voice_segments"]
        .as_array()
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    let idx = |g: &Value| g["dialogue_input_index"].as_i64().unwrap_or(-1);
    segs.sort_by_key(|g| idx(g));
    if segs.iter().map(|g| idx(g)).ne(0..n as i64) {
        bail!("{} voice segments for {n} lines", segs.len());
    }
    let al = alignment(d)?;
    let total = x.len() as f64 / sr as f64;
    let quiet = silences(x, sr, 0.08);
    let mut cuts = vec![(0.0, 0.0)];
    for g in &segs[1..] {
        let b = g["start_time_seconds"]
            .as_f64()
            .ok_or_else(|| anyhow!("a voice segment has no start time"))?;
        let last = cuts.last().unwrap().1;
        let mut best: Option<(f64, f64)> = None;
        for &q in &quiet {
            if q.1 > b + TURN_SEARCH.0 && q.0 < b + TURN_SEARCH.1 && q.0 > last {
                let better =
                    best.is_none_or(|p| (q.0 - b - RUN_ON).abs() < (p.0 - b - RUN_ON).abs());
                if better {
                    best = Some(q);
                }
            }
        }
        cuts.push(best.unwrap_or((b, b)));
    }
    cuts.push((total, total));
    let (mut out, mut prev): (Vec<Part>, Option<f64>) = (vec![], None);
    for (k, g) in segs.iter().enumerate() {
        let lo = g["character_start_index"].as_u64().unwrap_or(0) as usize;
        let hi = (g["character_end_index"].as_u64().unwrap_or(0) as usize).min(al.len());
        let lo = lo.min(hi);
        if hi <= lo
            || !spoken_chars(&al[lo..hi], 0.0)
                .iter()
                .any(|c| c.0.is_alphanumeric())
        {
            bail!("line {k} has no spoken word");
        }
        let s0 = if k > 0 {
            cuts[k].1
        } else {
            quiet.iter().find(|q| q.0 <= 0.0).map_or(0.0, |q| q.1)
        };
        let s1 = if k + 1 < n {
            cuts[k + 1].0
        } else {
            quiet
                .iter()
                .rev()
                .find(|q| q.1 >= total - 0.01)
                .map_or(total, |q| q.0)
        };
        if s1 - s0 < 0.1 {
            bail!("line {k} sounds for {:.2} s", s1 - s0);
        }
        let t0 = match prev {
            None => (s0 - LINE_PAD).max(0.0),
            Some(p) => p.max(s0 - LINE_PAD),
        };
        let t1 = total.min(s1 + LINE_PAD);
        let at = |t: f64| ((t * sr as f64).round_ties_even().max(0.0) as usize).min(x.len());
        let (a, b) = (at(t0), at(t1));
        let y = x[a..b.max(a)].to_vec();
        let m = |v: f64| round_to(v.max(t0).min(t1) - t0, 4);
        let sub: Vec<(char, f64, f64)> = al[lo..hi]
            .iter()
            .map(|&(c, s, e)| (c, m(s), m(e)))
            .collect();
        let (spoken, words) = words_from_alignment(&sub);
        out.push(Part {
            x: y,
            spoken,
            words,
            chars: spoken_chars(&sub, 0.0),
            gap_before: prev.map(|p| round_to(t0 - p, 3)),
        });
        prev = Some(t1);
    }
    Ok(out)
}

/// Estimated speaking time of a line, never under 1.4 s so a caption can be read (`prep.caption_seconds`).
pub fn caption_seconds(text: &str) -> f64 {
    round_to(
        (text.split_whitespace().count() as f64 / WORDS_PER_SECOND + 0.4).max(1.4),
        3,
    )
}

fn action(t: &Turn) -> String {
    if t.action.is_empty() {
        "none".into()
    } else {
        t.action.clone()
    }
}

/// A captioned line (13:4:2a, `prep.prep_captioned`): display text and estimated seconds, no voice.
pub fn captioned_line(t: &Turn, i: usize) -> plan::Line {
    let text = display(&t.say);
    plan::Line {
        i,
        speaker: SLOTS[t.slot].to_string(),
        seconds: caption_seconds(&text),
        text,
        action: action(t),
        chunk: None,
        gap_before: None,
        voice: None,
    }
}

/// `prep.VOICE_ID`: `[A-Za-z0-9_]{8,64}`.
pub fn valid_voice(v: &str) -> bool {
    (8..=64).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Samples as the line's wav holds them: `clip(round(x * 32767), -32768, 32767)` (`voice.write_wav`).
pub fn pcm(x: &[f32]) -> Pcm {
    Pcm {
        sr: SR,
        x: x.iter()
            .map(|&v| {
                (v as f64 * 32767.0)
                    .round_ties_even()
                    .clamp(-32768.0, 32767.0) as i16
            })
            .collect(),
    }
}

/// The line `prep` writes for voiced audio: spoken text, seconds, character times and M, B and P moments.
fn voiced_line(
    t: &Turn,
    i: usize,
    x: Vec<f32>,
    spoken: String,
    words: &[(String, f64, f64)],
    chars: Vec<CharTime>,
    chunk: Option<i64>,
    gap_before: Option<f64>,
) -> plan::Line {
    let bilabials = if words.is_empty() {
        vec![]
    } else {
        lipsync::bilabial_times(&x, SR, &spoken, words, PULL)
            .into_iter()
            .map(|b| b.0)
            .collect()
    };
    plan::Line {
        i,
        speaker: SLOTS[t.slot].to_string(),
        seconds: round_to(x.len() as f64 / SR as f64, 3),
        text: spoken,
        action: action(t),
        chunk,
        gap_before,
        voice: Some(plan::Voice {
            pcm: pcm(&x),
            chars,
            bilabials,
        }),
    }
}

/// The response's compressed audio.
fn audio_bytes(d: &Value) -> Result<Vec<u8>> {
    let b64 = d["audio_base64"]
        .as_str()
        .ok_or_else(|| anyhow!("the response has no audio"))?;
    base64::engine::general_purpose::STANDARD
        .decode(b64)
        .context("the response's audio is not base64")
}

/// The voice each slot starts a date in: the human's choice when it is a valid voice id, else the cast voice.
pub fn voices_of(chosen: &[Option<String>; 2]) -> [String; 2] {
    [0, 1].map(|s| match &chosen[s] {
        Some(v) if valid_voice(v) => v.clone(),
        _ => CAST_VOICES[s].to_string(),
    })
}

/// Voices a date's lines (5:4:21i, 13:9:1d) with the current voice of each slot.
pub struct Voicer<'a> {
    pub api: Option<&'a ElevenLabs>,
    pub store: &'a mut dyn SpeechStore,
    /// The voice each slot speaks in now.
    pub voices: [String; 2],
    /// Each slot's cast voice, which takes over from a refused chosen voice.
    pub cast: [String; 2],
    /// What happened, a line each (`VOICE MISSING` lines also go to stderr).
    pub log: Vec<String>,
    missing: HashSet<String>,
}

enum Stretch {
    Done(Vec<plan::Line>),
    Failed(String),
}

impl<'a> Voicer<'a> {
    /// `chosen`: the voice the human chose per slot (13:9:1d), used when it is a valid voice id.
    pub fn new(
        api: Option<&'a ElevenLabs>,
        store: &'a mut dyn SpeechStore,
        chosen: [Option<String>; 2],
    ) -> Self {
        let cast = CAST_VOICES.map(String::from);
        let voices = voices_of(&chosen);
        Voicer {
            api,
            store,
            voices,
            cast,
            log: vec![],
            missing: HashSet::new(),
        }
    }

    fn say(&mut self, msg: String) {
        self.log.push(msg);
    }

    /// Voices lines `idx` (consecutive indexes into `turns`) together as `prep.voice_lines` does: a plan::Line per
    /// index, `chunk` the stretch's first index (None when voiced alone). A kept response is used without calling
    /// the API; every paid response is kept the moment it arrives, before it is split.
    pub fn voice(&mut self, turns: &[Turn], idx: &[usize]) -> Result<Vec<plan::Line>> {
        for &i in idx {
            let t = turns
                .get(i)
                .ok_or_else(|| anyhow!("line {i} is not in the date"))?;
            if t.slot >= 2 {
                bail!("line {i} has slot {}", t.slot);
            }
        }
        if idx.len() > 1 {
            match self.stretch(turns, idx)? {
                Stretch::Done(lines) => return Ok(lines),
                Stretch::Failed(why) => self.say(format!(
                    "lines {:02}-{:02}: dialogue failed ({}); voicing them line by line",
                    idx[0],
                    idx[idx.len() - 1],
                    why.chars().take(160).collect::<String>()
                )),
            }
        }
        let lines: Result<Vec<_>> = idx.iter().map(|&i| self.alone(turns, i)).collect();
        match (&lines, self.api) {
            (Err(_), None) => lines.with_context(|| {
                format!(
                    "lines {:02}-{:02}: no ElevenLabs key and their speech is not kept",
                    idx[0],
                    idx[idx.len() - 1]
                )
            }),
            _ => lines,
        }
    }

    fn stretch(&mut self, turns: &[Turn], idx: &[usize]) -> Result<Stretch> {
        let inputs: Vec<(String, String)> = idx
            .iter()
            .map(|&i| (voiced(&turns[i]), self.voices[turns[i].slot].clone()))
            .collect();
        let name = dialogue_name(&inputs);
        let span = format!("{:02}-{:02}", idx[0], idx[idx.len() - 1]);
        let d = match self.store.get(&name) {
            Some(d) => {
                self.say(format!("lines {span}: dialogue kept from an earlier try"));
                d
            }
            None => {
                let Some(api) = self.api else {
                    return Ok(Stretch::Failed(format!(
                        "no ElevenLabs key and no kept {name}"
                    )));
                };
                let d = match api.dialogue(&inputs) {
                    Ok(d) => d,
                    Err(e) => return Ok(Stretch::Failed(format!("{e:#}"))),
                };
                self.store
                    .put(&name, &d)
                    .with_context(|| format!("keeping {name}"))?;
                self.say(format!(
                    "lines {span}: dialogue billed {} characters",
                    d["billed"]
                ));
                d
            }
        };
        // a response without audio is a failed stretch; audio ffmpeg cannot decode is an error (as in Python)
        let x = match audio_bytes(&d) {
            Ok(b) => decode(&b, SR).with_context(|| format!("lines {span}"))?,
            Err(e) => return Ok(Stretch::Failed(format!("{e:#}"))),
        };
        let parts = match split_dialogue(&d, idx.len(), SR, &x) {
            Ok(p) => p,
            Err(e) => return Ok(Stretch::Failed(format!("{e:#}"))),
        };
        let chunk = Some(idx[0] as i64);
        Ok(Stretch::Done(
            idx.iter()
                .zip(parts)
                .map(|(&i, p)| {
                    voiced_line(
                        &turns[i],
                        i,
                        p.x,
                        p.spoken,
                        &p.words,
                        p.chars,
                        chunk,
                        p.gap_before,
                    )
                })
                .collect(),
        ))
    }

    /// One line by itself, in its slot's voice; a refused chosen voice hands the slot to its cast voice.
    fn alone(&mut self, turns: &[Turn], i: usize) -> Result<plan::Line> {
        let t = &turns[i];
        let text = voiced(t);
        let d = match self.speak(&text, t.slot) {
            Ok(d) => d,
            Err(e) => {
                let s = t.slot;
                let refused = e.downcast_ref::<StatusError>().is_some();
                if !refused || self.voices[s] == self.cast[s] {
                    return Err(e.context(format!("voicing line {i}")));
                }
                let gone = self.voices[s].clone();
                let msg = format!(
                    "VOICE MISSING: chosen voice {gone} for {} refused by ElevenLabs ({}); using the cast voice {} for the rest of this date",
                    SLOTS[s],
                    e.to_string().chars().take(200).collect::<String>(),
                    self.cast[s]
                );
                if self.missing.insert(gone) {
                    eprintln!("{msg}");
                }
                self.say(msg);
                self.voices[s] = self.cast[s].clone();
                self.speak(&text, s)
                    .with_context(|| format!("voicing line {i}"))?
            }
        };
        let x = decode(&audio_bytes(&d)?, SR).with_context(|| format!("line {i}"))?;
        let al = alignment(&d).with_context(|| format!("line {i}"))?;
        let (spoken, words) = words_from_alignment(&al);
        let chars = spoken_chars(&al, 0.0);
        Ok(voiced_line(t, i, x, spoken, &words, chars, None, None))
    }

    /// A line's response in slot `s`'s current voice: kept, else paid for and kept at once.
    fn speak(&mut self, text: &str, s: usize) -> Result<Value> {
        let voice = self.voices[s].clone();
        let name = speak_name(text, &voice);
        if let Some(d) = self.store.get(&name) {
            return Ok(d);
        }
        let api = self
            .api
            .ok_or_else(|| anyhow!("no ElevenLabs key and no kept {name}"))?;
        let d = api.speak(text, &voice)?;
        self.store
            .put(&name, &d)
            .with_context(|| format!("keeping {name}"))?;
        Ok(d)
    }
}
