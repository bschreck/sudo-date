//! Implements 13:14:1h, 5:4:21i, 13:9:1d, 13:4:2a: the date's speech with fake ElevenLabs responses, ported from
//! `tests/test_dialogue.py` (chunking at line boundaries, tone tags, the split into lines in the pauses with the
//! pauses kept, a kept stretch paid for once, the per-line fallback for a failed stretch) and
//! `tests/test_captioned.py` (a refused chosen voice falls back to the cast voice), plus what the port adds: the
//! request bodies, the keys shared with Python's `checkpoint.digest`, the cast voices of the persona files, and
//! audio through a real mp3 and `ffmpeg`. No network, keys or art.

mod common;

use base64::Engine;
use common::tmp;
use dma_film::lipsync::Pcm;
use dma_film::sound;
use dma_film::voice::{self, ElevenLabs, Http, Reply, SR, SpeechStore, Turn, Voicer};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::process::Command;
use std::sync::{Arc, Mutex};

fn tone(seconds: f64, sr: u32, f: f64) -> Vec<f32> {
    let n = (seconds * sr as f64).round() as usize;
    (0..n)
        .map(|i| (0.3 * (2.0 * std::f64::consts::PI * f * i as f64 / sr as f64).sin()) as f32)
        .collect()
}

/// Characters spread evenly over each line's span; segments meet end to end as ElevenLabs' do.
fn alignment(texts: &[String], spans: &[(f64, f64)]) -> (Value, Vec<Value>) {
    let (mut chars, mut st, mut en, mut segs) = (vec![], vec![], vec![], vec![]);
    for (k, (txt, &(a, b))) in texts.iter().zip(spans).enumerate() {
        let lo = chars.len();
        let cs: Vec<char> = txt.chars().collect();
        let n = cs.len() as f64;
        for (j, c) in cs.iter().enumerate() {
            chars.push(c.to_string());
            st.push(a + (b - a) * j as f64 / n);
            en.push(a + (b - a) * (j + 1) as f64 / n);
        }
        segs.push(
            json!({"voice_id": "v", "dialogue_input_index": k, "character_start_index": lo,
                         "character_end_index": chars.len()}),
        );
    }
    for k in 0..segs.len() {
        let start = if k == 0 {
            0.0
        } else {
            segs[k - 1]["end_time_seconds"].as_f64().unwrap()
        };
        let end = en[segs[k]["character_end_index"].as_u64().unwrap() as usize - 1];
        segs[k]["start_time_seconds"] = json!(start);
        segs[k]["end_time_seconds"] = json!(end);
    }
    (
        json!({"characters": chars, "character_start_times_seconds": st, "character_end_times_seconds": en}),
        segs,
    )
}

const SOUNDS: [(f64, f64); 3] = [(0.1, 1.2), (1.95, 3.4), (4.15, 5.0)];

/// Three lines whose voices run 0.15 s past their last character, then pause 0.75 s (as measured on v3).
fn dialogue(texts: &[String]) -> (Value, Vec<f32>) {
    let mut x = vec![0f32; (5.3 * SR as f64) as usize];
    for &(a, b) in &SOUNDS {
        let t = tone(b - a, SR, 160.0);
        let i = (a * SR as f64) as usize;
        x[i..i + t.len()].copy_from_slice(&t);
    }
    let spans: Vec<(f64, f64)> = SOUNDS.iter().map(|&(a, b)| (a, b - 0.15)).collect();
    let (al, segs) = alignment(texts, &spans);
    (
        json!({"alignment": al, "voice_segments": segs, "audio_base64": "", "request_id": "req1", "billed": 40}),
        x,
    )
}

/// Audio as ElevenLabs sends it: mp3 at 44.1 kHz, base64.
fn mp3(x: &[f32]) -> String {
    let d = tmp("mp3");
    let (wav, out) = (d.join("a.wav"), d.join("a.mp3"));
    sound::write_wav(&wav, &sound::pcm16(x), SR).unwrap();
    let ok = Command::new("ffmpeg")
        .args(["-loglevel", "error", "-y", "-i"])
        .arg(&wav)
        .args(["-ar", "44100", "-c:a", "libmp3lame", "-b:a", "128k"])
        .arg(&out)
        .status()
        .unwrap()
        .success();
    assert!(ok, "ffmpeg encodes mp3");
    base64::engine::general_purpose::STANDARD.encode(std::fs::read(&out).unwrap())
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|t| t.to_string()).collect()
}

type Call = (String, Value);
type Answer = Box<dyn Fn(&str, &Value) -> Reply + Send + Sync>;

/// A fake ElevenLabs: records each request and answers from `reply`.
struct Fake {
    calls: Arc<Mutex<Vec<Call>>>,
    reply: Answer,
}

impl Http for Fake {
    fn post(&self, url: &str, api_key: &str, body: &Value) -> anyhow::Result<Reply> {
        assert_eq!(api_key, "test-key");
        self.calls
            .lock()
            .unwrap()
            .push((url.to_string(), body.clone()));
        Ok((self.reply)(url, body))
    }
}

fn ok(v: Value, cost: u64) -> Reply {
    Reply {
        status: 200,
        request_id: Some("req1".into()),
        character_cost: Some(cost),
        body: serde_json::to_vec(&v).unwrap(),
    }
}

fn refused() -> Reply {
    Reply {
        status: 400,
        request_id: None,
        character_cost: None,
        body: br#"{"detail":{"status":"voice_not_found"}}"#.to_vec(),
    }
}

/// A one-line response: a 1 s tone with the text's characters spread over it.
fn line_response(text: &str) -> Value {
    let (al, _) = alignment(&[text.to_string()], &[(0.1, 0.9)]);
    json!({"audio_base64": mp3(&tone(1.0, SR, 200.0)), "alignment": al})
}

/// ElevenLabs as the tests want it: dialogue answers the synthetic three-line stretch (refused when `fail` or for
/// a voice in `gone`), speak answers a line (refused for a voice in `gone`).
fn fake(fail: bool, gone: &'static [&'static str]) -> (ElevenLabs, Arc<Mutex<Vec<Call>>>) {
    let calls = Arc::new(Mutex::new(vec![]));
    let mut api = ElevenLabs::new("test-key".into());
    api.http = Box::new(Fake {
        calls: calls.clone(),
        reply: Box::new(move |url, body| {
            if url.contains("text-to-dialogue") {
                let ins = body["inputs"].as_array().unwrap();
                let voices: Vec<&str> = ins
                    .iter()
                    .map(|i| i["voice_id"].as_str().unwrap())
                    .collect();
                if fail || voices.iter().any(|v| gone.contains(v)) {
                    return refused();
                }
                let texts: Vec<String> = ins
                    .iter()
                    .map(|i| i["text"].as_str().unwrap().into())
                    .collect();
                let (mut d, x) = dialogue(&texts);
                d["audio_base64"] = json!(mp3(&x));
                d.as_object_mut().unwrap().remove("request_id");
                d.as_object_mut().unwrap().remove("billed");
                ok(d, 40)
            } else {
                if gone.iter().any(|v| url.contains(v)) {
                    return refused();
                }
                ok(line_response(body["text"].as_str().unwrap()), 12)
            }
        }),
    });
    (api, calls)
}

#[derive(Default)]
struct Store {
    kept: HashMap<String, Value>,
    puts: Vec<String>,
    gets: Vec<String>,
}

impl SpeechStore for Store {
    fn get(&mut self, name: &str) -> Option<Value> {
        self.gets.push(name.to_string());
        self.kept.get(name).cloned()
    }
    fn put(&mut self, name: &str, v: &Value) -> anyhow::Result<()> {
        self.puts.push(name.to_string());
        self.kept.insert(name.to_string(), v.clone());
        Ok(())
    }
}

fn turns() -> Vec<Turn> {
    let t = |say: &str, tone: &str, slot| Turn {
        say: say.into(),
        tone: tone.into(),
        action: "none".into(),
        slot,
    };
    vec![
        t("Hello there.", "warm", 0),
        t("Maybe bread?", "curious", 1),
        t("Yes.", "sincere", 0),
        t("Then we walk.", "playful", 1),
        t("Lovely, more bread.", "amused", 0),
    ]
}

fn have_ffmpeg() -> bool {
    Command::new("ffmpeg").arg("-version").output().is_ok()
}

#[test]
fn chunks_and_tone_tags() {
    assert_eq!(
        voice::chunks(&[(0, 500), (1, 900), (2, 600), (3, 100), (5, 10)], 1800),
        vec![vec![0, 1], vec![2, 3], vec![5]]
    );
    assert_eq!(
        voice::chunks(&[(0, 3000), (1, 10), (2, 10)], 1800),
        vec![vec![0], vec![1, 2]],
        "too long for a stretch: alone"
    );
    let t = |say: &str, tone: &str| Turn {
        say: say.into(),
        tone: tone.into(),
        ..Default::default()
    };
    assert_eq!(
        voice::voiced(&t("Hi there.", "playful")),
        "[playfully] Hi there."
    );
    assert_eq!(voice::voiced(&t("[laughs] Hi.", "playful")), "[laughs] Hi.");
    assert_eq!(voice::voiced(&t("Hi.", "unknown")), "Hi.");
    assert_eq!(voice::voiced(&t("  Hi. \n", "wistful")), "[wistfully] Hi.");
    assert_eq!(voice::TONE_TAG.len(), 9);
}

#[test]
fn display_and_caption_seconds() {
    assert_eq!(voice::display("[sighs] Oh [warmly] hi"), "Oh hi");
    assert_eq!(voice::display("  a\n\tb [x"), "a b [x");
    assert_eq!(voice::display("[a]b[c]"), "b");
    // round(max(1.4, words / 2.6 + 0.4), 3), as Python computed them
    assert_eq!(voice::caption_seconds("Hi there friend"), 1.554);
    assert_eq!(voice::caption_seconds("one"), 1.4);
    assert_eq!(voice::caption_seconds("a b c d e f g h i j k l"), 5.015);
    assert_eq!(voice::caption_seconds(""), 1.4);
    let l = voice::captioned_line(
        &Turn {
            say: "[laughs] Hi there friend".into(),
            tone: "amused".into(),
            action: "".into(),
            slot: 1,
        },
        7,
    );
    assert_eq!(
        (
            l.i,
            l.speaker.as_str(),
            l.text.as_str(),
            l.seconds,
            l.action.as_str()
        ),
        (7, "bram", "Hi there friend", 1.554, "none")
    );
    assert!(l.voice.is_none() && l.chunk.is_none() && l.gap_before.is_none());
}

#[test]
fn keys_match_pythons_checkpoint_digest() {
    // python3: hashlib.sha256(json.dumps(parts, sort_keys=True, default=str).encode()).hexdigest()[:16]
    let ins = vec![
        (
            "[warmly] Hello there.".to_string(),
            "cgSgspJ2msm6clMCkdW9".to_string(),
        ),
        (
            "[curiously] café 😊 \"q\" \\ \n\t\u{1}\u{7f}".to_string(),
            "JBFqnCBsd6RMkjVDRZzb".to_string(),
        ),
    ];
    assert_eq!(voice::dialogue_name(&ins), "dlg-687dbf532b457dcc.json");
    assert_eq!(
        voice::speak_name("[warmly] Hello there.", "cgSgspJ2msm6clMCkdW9"),
        "tts-411ab4bfa62b8514.json"
    );
    assert_eq!(
        voice::speak_name("café 😊", "JBFqnCBsd6RMkjVDRZzb"),
        "tts-607432a9d76a272e.json"
    );
    let o = json!({"b": 1, "a": [null, "é"], "c": 0.5, "d": true});
    assert_eq!(
        voice::py_json(&o),
        r#"{"a": [null, "\u00e9"], "b": 1, "c": 0.5, "d": true}"#
    );
    assert_eq!(voice::digest(&json!([o])), "3936a57f1195b5c1"); // digest(o): parts are a tuple
    assert_eq!(
        voice::py_json(&json!("a\"\\\n\r\t\u{8}\u{c}\u{1}\u{7f} café 😊")),
        r#""a\"\\\n\r\t\b\f\u0001\u007f caf\u00e9 \ud83d\ude0a""#
    );
}

#[test]
fn cast_voices_are_the_personas() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../studio/dates/personas");
    for (k, slot) in ["ada", "bram"].iter().enumerate() {
        let t: toml::Table = std::fs::read_to_string(root.join(format!("{slot}.toml")))
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(
            t["elevenlabs_voice_id"].as_str(),
            Some(voice::CAST_VOICES[k]),
            "{slot}"
        );
    }
    assert!(voice::CAST_VOICES.iter().all(|v| voice::valid_voice(v)));
    assert!(!voice::valid_voice("short") && !voice::valid_voice("has-dash-in-it"));
}

#[test]
fn split_cuts_in_the_pause_and_keeps_it() {
    let texts = s(&["[warmly] Hello there.", "Maybe bread?", "Yes."]);
    let (d, x) = dialogue(&texts);
    let parts = voice::split_dialogue(&d, 3, SR, &x).unwrap();
    let spoken: Vec<&str> = parts.iter().map(|p| p.spoken.as_str()).collect();
    assert_eq!(spoken, ["Hello there.", "Maybe bread?", "Yes."]);
    assert_eq!(parts[0].gap_before, None);
    let sr = SR as f64;
    for (k, p) in parts.iter().enumerate() {
        let loud: Vec<usize> = (0..p.x.len()).filter(|&i| p.x[i].abs() > 0.01).collect();
        let (first, last) = (loud[0] as f64 / sr, *loud.last().unwrap() as f64 / sr);
        assert!(
            (first - voice::LINE_PAD).abs() < 0.02 || (k == 0 && first < 0.11),
            "a line starts on its own sound"
        );
        assert!(
            (p.x.len() as f64 / sr - last - voice::LINE_PAD).abs() < 0.02,
            "the voice's run past its last character is kept"
        );
        let len = p.x.len() as f64 / sr;
        assert!(
            p.words
                .iter()
                .all(|(_, a, b)| 0.0 <= *a && a <= b && *b <= len)
        );
    }
    // the pause between turns (0.75 s of silence) is kept as the next line's gap, less the pads
    for p in &parts[1..] {
        assert!((p.gap_before.unwrap() - (0.75 - 2.0 * voice::LINE_PAD)).abs() < 0.02);
    }
    // word times are the alignment's, measured from the cut
    let t0 = SOUNDS[1].0 - voice::LINE_PAD;
    assert_eq!(parts[1].words[0].0, "Maybe");
    assert!((parts[1].words[0].1 - (SOUNDS[1].0 - t0)).abs() < 0.02);
    let c0: String = parts[0].chars.iter().map(|c| c.0).take(6).collect();
    assert_eq!(c0, " Hello", "tags are never timed");
    assert!(
        parts[1]
            .chars
            .iter()
            .all(|c| c.1 >= 0.0 && c.2 <= parts[1].x.len() as f64 / sr)
    );
    // times are rounded as Python rounds them
    assert!(
        parts[1]
            .chars
            .iter()
            .all(|c| (c.1 * 1e4 - (c.1 * 1e4).round()).abs() < 1e-6)
    );
    assert!(
        voice::split_dialogue(&d, 4, SR, &x).is_err(),
        "segments that do not match the lines"
    );
    let mut empty = d.clone();
    empty["voice_segments"][2]["character_start_index"] =
        empty["voice_segments"][2]["character_end_index"].clone();
    assert!(
        voice::split_dialogue(&empty, 3, SR, &x).is_err(),
        "a line with no spoken word"
    );
}

#[test]
fn silences_are_runs_of_quiet_frames() {
    let mut x = tone(0.5, SR, 160.0);
    x.extend(vec![0.0; (0.2 * SR as f64) as usize]);
    x.extend(tone(0.3, SR, 160.0));
    x.extend(vec![0.0; (0.05 * SR as f64) as usize]); // too short to count
    x.extend(tone(0.3, SR, 160.0));
    assert_eq!(voice::silences(&x, SR, 0.08), vec![(0.5, 0.7)]);
}

#[test]
fn a_stretch_is_voiced_as_one_dialogue_and_kept_before_it_is_split() {
    if !have_ffmpeg() {
        eprintln!("no ffmpeg: skipped");
        return;
    }
    let (api, calls) = fake(false, &[]);
    let mut store = Store::default();
    let ts = turns();
    let mut v = Voicer::new(Some(&api), &mut store, [None, None]);
    let lines = v.voice(&ts, &[0, 1, 2]).unwrap();
    drop(v);
    // exactly one request: the stretch, with only the fields Text to Dialogue takes (5:4:21i)
    let calls = calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1);
    let (url, body) = &calls[0];
    assert_eq!(
        url,
        "https://api.elevenlabs.io/v1/text-to-dialogue/with-timestamps?output_format=mp3_44100_128"
    );
    let mut keys: Vec<&String> = body.as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(keys, ["inputs", "model_id", "settings"]);
    assert_eq!(body["model_id"], "eleven_v3");
    assert_eq!(body["settings"], json!({"stability": 0.5}));
    assert_eq!(
        body["inputs"],
        json!([
            {"text": "[warmly] Hello there.", "voice_id": voice::CAST_VOICES[0]},
            {"text": "[curiously] Maybe bread?", "voice_id": voice::CAST_VOICES[1]},
            {"text": "[sincerely] Yes.", "voice_id": voice::CAST_VOICES[0]},
        ])
    );
    // kept under the name Python would give it, with request_id and billed added
    let inputs: Vec<(String, String)> = [0, 1, 2]
        .iter()
        .map(|&i| {
            (
                voice::voiced(&ts[i]),
                voice::CAST_VOICES[ts[i].slot].to_string(),
            )
        })
        .collect();
    let name = voice::dialogue_name(&inputs);
    assert_eq!(store.puts, std::slice::from_ref(&name));
    assert_eq!(store.kept[&name]["request_id"], "req1");
    assert_eq!(store.kept[&name]["billed"], 40);
    // the lines, cut in the pauses (through a real mp3 and ffmpeg)
    assert_eq!(lines.len(), 3);
    let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(texts, ["Hello there.", "Maybe bread?", "Yes."]);
    assert_eq!(
        lines.iter().map(|l| l.speaker.as_str()).collect::<Vec<_>>(),
        ["ada", "bram", "ada"]
    );
    assert!(
        lines
            .iter()
            .all(|l| l.chunk == Some(0) && l.action == "none")
    );
    assert_eq!(lines[0].gap_before, None);
    for l in &lines[1..] {
        let g = l.gap_before.unwrap();
        assert!((g - (0.75 - 2.0 * voice::LINE_PAD)).abs() < 0.04, "gap {g}");
    }
    for (l, &(a, b)) in lines.iter().zip(&SOUNDS) {
        let vo = l.voice.as_ref().unwrap();
        assert_eq!(vo.pcm.sr, 48000);
        assert_eq!(
            l.seconds,
            (vo.pcm.x.len() as f64 / 48000.0 * 1000.0).round() / 1000.0
        );
        assert!(
            (l.seconds - (b - a + 2.0 * voice::LINE_PAD)).abs() < 0.05 || l.i == 0,
            "{}",
            l.seconds
        );
        assert!(!vo.chars.is_empty());
    }
    assert!(
        !lines[1].voice.as_ref().unwrap().bilabials.is_empty(),
        "Maybe bread? has an M and a B"
    );
}

#[test]
fn a_kept_stretch_is_used_with_no_call() {
    if !have_ffmpeg() {
        eprintln!("no ffmpeg: skipped");
        return;
    }
    let ts = turns();
    let (api, calls) = fake(false, &[]);
    let mut store = Store::default();
    let first = Voicer::new(Some(&api), &mut store, [None, None])
        .voice(&ts, &[0, 1, 2])
        .unwrap();
    assert_eq!(calls.lock().unwrap().len(), 1);
    // a retry, with and without a key: nothing is paid for again
    let again = Voicer::new(Some(&api), &mut store, [None, None])
        .voice(&ts, &[0, 1, 2])
        .unwrap();
    let mut v = Voicer::new(None, &mut store, [None, None]);
    let keyless = v.voice(&ts, &[0, 1, 2]).unwrap();
    assert!(v.log.iter().any(|l| l.contains("kept")));
    drop(v);
    assert_eq!(
        calls.lock().unwrap().len(),
        1,
        "a kept stretch is not paid for again"
    );
    assert_eq!(store.puts.len(), 1);
    for k in 0..3 {
        assert_eq!(again[k].gap_before, first[k].gap_before);
        assert_eq!(
            keyless[k].voice.as_ref().unwrap().pcm.x,
            first[k].voice.as_ref().unwrap().pcm.x
        );
    }
}

#[test]
fn speech_not_kept_without_a_key_is_an_error_naming_the_lines() {
    let ts = turns();
    let mut store = Store::default();
    let mut v = Voicer::new(None, &mut store, [None, None]);
    let e = format!("{:#}", v.voice(&ts, &[1, 2]).unwrap_err());
    assert!(
        e.contains("lines 01-02") && e.contains("no ElevenLabs key"),
        "{e}"
    );
    let e = format!("{:#}", v.voice(&ts, &[3]).unwrap_err());
    assert!(e.contains("03") && e.contains("tts-"), "{e}");
}

#[test]
fn a_failed_stretch_is_voiced_line_by_line() {
    if !have_ffmpeg() {
        eprintln!("no ffmpeg: skipped");
        return;
    }
    let ts = turns();
    let (api, calls) = fake(true, &[]);
    let mut store = Store::default();
    let mut v = Voicer::new(Some(&api), &mut store, [None, None]);
    let lines = v.voice(&ts, &[0, 1, 2]).unwrap();
    assert!(v.log.iter().any(|l| l.contains("dialogue failed")));
    drop(v);
    let calls = calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 4);
    assert!(calls[0].0.contains("text-to-dialogue"));
    for (k, (url, body)) in calls[1..].iter().enumerate() {
        let i = k;
        let vid = voice::CAST_VOICES[ts[i].slot];
        assert_eq!(
            url,
            &format!(
                "https://api.elevenlabs.io/v1/text-to-speech/{vid}/with-timestamps?output_format=mp3_44100_128"
            )
        );
        assert_eq!(
            body,
            &json!({"text": voice::voiced(&ts[i]), "model_id": "eleven_v3", "voice_settings": {"stability": 0.5}})
        );
    }
    assert!(
        lines
            .iter()
            .all(|l| l.chunk.is_none() && l.gap_before.is_none())
    );
    assert_eq!(lines[1].text, "Maybe bread?");
    assert_eq!(store.puts.len(), 3);
    assert!(store.puts.iter().all(|n| n.starts_with("tts-")));
    assert_eq!(
        store.puts[0],
        voice::speak_name("[warmly] Hello there.", voice::CAST_VOICES[0])
    );
    assert_eq!(store.kept[&store.puts[0]]["billed"], 12);
}

#[test]
fn a_response_that_does_not_split_is_kept_then_voiced_line_by_line() {
    if !have_ffmpeg() {
        eprintln!("no ffmpeg: skipped");
        return;
    }
    let ts = turns();
    let calls = Arc::new(Mutex::new(vec![]));
    let mut api = ElevenLabs::new("test-key".into());
    api.http = Box::new(Fake {
        calls: calls.clone(),
        reply: Box::new(|url, body| {
            if url.contains("text-to-dialogue") {
                let texts: Vec<String> = body["inputs"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|i| i["text"].as_str().unwrap().into())
                    .collect();
                let (mut d, x) = dialogue(&texts);
                d["audio_base64"] = json!(mp3(&x));
                d["voice_segments"].as_array_mut().unwrap().pop(); // two segments for three lines
                ok(d, 40)
            } else {
                ok(line_response(body["text"].as_str().unwrap()), 12)
            }
        }),
    });
    let mut store = Store::default();
    let lines = Voicer::new(Some(&api), &mut store, [None, None])
        .voice(&ts, &[0, 1, 2])
        .unwrap();
    assert_eq!(lines.len(), 3);
    assert!(
        store.puts[0].starts_with("dlg-"),
        "paid for, so kept before it is split"
    );
    assert_eq!(store.puts.len(), 4);
    assert_eq!(calls.lock().unwrap().len(), 4);
}

#[test]
fn a_refused_chosen_voice_falls_back_to_the_cast_voice() {
    if !have_ffmpeg() {
        eprintln!("no ffmpeg: skipped");
        return;
    }
    let ts = turns();
    let (api, calls) = fake(false, &["goneVoice01"]);
    let mut store = Store::default();
    let mut v = Voicer::new(
        Some(&api),
        &mut store,
        [Some("goneVoice01".into()), Some("bad id!".into())],
    );
    assert_eq!(
        v.voices[1],
        voice::CAST_VOICES[1],
        "an invalid id is not used"
    );
    let lines = v.voice(&ts, &[0, 1, 2]).unwrap();
    assert_eq!(lines.len(), 3);
    assert_eq!(
        v.voices[0],
        voice::CAST_VOICES[0],
        "the slot speaks in its cast voice from now on"
    );
    assert_eq!(
        v.log
            .iter()
            .filter(|l| l.starts_with("VOICE MISSING"))
            .count(),
        1
    );
    // a later stretch is voiced together in the cast voice
    let later = v.voice(&ts, &[3, 4]).unwrap();
    assert!(later.iter().all(|l| l.chunk == Some(3)));
    drop(v);
    let calls = calls.lock().unwrap().clone();
    let voices: Vec<String> = calls
        .iter()
        .map(|(url, body)| {
            if url.contains("text-to-dialogue") {
                format!(
                    "dialogue:{}",
                    body["inputs"][0]["voice_id"].as_str().unwrap()
                )
            } else {
                url.split('/').nth(5).unwrap().to_string()
            }
        })
        .collect();
    let (a, b) = (voice::CAST_VOICES[0], voice::CAST_VOICES[1]);
    assert_eq!(
        voices,
        [
            "dialogue:goneVoice01".to_string(),
            "goneVoice01".into(),
            a.into(),
            b.into(),
            a.into(),
            format!("dialogue:{b}"),
        ]
    );
    // with no cast voice to fall back to, the provider's refusal is the error
    let (api, _) = fake(false, &["JBFqnCBsd6RMkjVDRZzb"]);
    let mut store = Store::default();
    let mut v = Voicer::new(Some(&api), &mut store, [None, None]);
    let e = format!("{:#}", v.voice(&ts, &[1]).unwrap_err());
    assert!(e.contains("HTTP 400") && e.contains("line 1"), "{e}");
}

#[test]
fn pcm_is_written_as_python_writes_the_line_wav() {
    let p: Pcm = voice::pcm(&[0.0, 0.5, -0.5, 1.0, -1.0, 2.0, -2.0]);
    assert_eq!(p.sr, 48000);
    // clip(round(x * 32767), -32768, 32767), numpy's round being half to even
    assert_eq!(p.x, [0, 16384, -16384, 32767, -32767, 32767, -32768]);
}

/// 13:14:7k: a film try voices once; a later try finds the kept responses and needs no key and makes no call.
#[test]
fn kept_speech_is_drawn_without_a_key() {
    use dma_film::work::{Kept, prepare};
    if !have_ffmpeg() {
        eprintln!("skipped: no ffmpeg");
        return;
    }
    let lines: Vec<Value> = turns()[..3]
        .iter()
        .map(|t| json!({"say": t.say, "tone": t.tone, "action": t.action, "slot": t.slot}))
        .collect();
    let file = json!({"name": "x", "url": "/x"});
    let w: dma_proto::film::FilmWork = serde_json::from_value(json!({
        "date_id": "00000000-0000-0000-0000-000000000001", "attempt": 1, "purpose": "main", "kind": "whole",
        "voiced": true, "seed": 7, "scene": "castle-library-cafe", "names": ["Ada", "Bram"], "lines": lines,
        "ended": true, "voices": [null, null], "scene_pack": file, "atlases": [file, file], "song": null,
        "speech": []}))
    .unwrap();
    let d = tmp("kept");
    let (api, calls) = fake(false, &[]);
    let mut kept = Kept {
        have: HashMap::new(),
        server: None,
        dir: d.to_path_buf(),
    };
    let first = prepare(&w, Some(&api), &mut kept, &mut |_| {}).unwrap();
    assert_eq!(first.len(), 3);
    let paid = calls.lock().unwrap().len();
    assert!(paid >= 1);
    assert!(
        kept.have
            .keys()
            .all(|k| k.starts_with("dlg-") || k.starts_with("tts-"))
    );

    // Again, with only what was kept and no key: the same lines, nothing called.
    let mut again = Kept {
        have: kept.have.clone(),
        server: None,
        dir: d.to_path_buf(),
    };
    let second = prepare(&w, None, &mut again, &mut |_| {}).unwrap();
    assert_eq!(calls.lock().unwrap().len(), paid);
    for (a, b) in first.iter().zip(&second) {
        assert_eq!((a.i, &a.text, a.seconds), (b.i, &b.text, b.seconds));
        assert_eq!(
            a.voice.as_ref().unwrap().pcm.x,
            b.voice.as_ref().unwrap().pcm.x
        );
    }
}
