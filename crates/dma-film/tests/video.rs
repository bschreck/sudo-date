//! Implements 13:14:8d, 13:14:10d, 5:4:21g, 5:4:21h: a whole date's video and its sound, without art, keys or
//! network. A ten-line date (voiced lines at 48 and 44.1 kHz, captioned lines, a song) rendered with made-up
//! atlases to a file `ffprobe` accepts; over fourteen voiced lines every frame's mouth is open exactly while the
//! mix is loud, with no lead, lag or drift (ported from `tests/test_dialogue.py`); the music bed's levels and
//! ducking (`tests/test_date.py`); and the resampler.

mod common;

use common::{art, tmp};
use dma_film::atlas::{Character, Scene};
use dma_film::date::DateDir;
use dma_film::draw::{Backend, Cpu};
use dma_film::lipsync::{self, Pcm};
use dma_film::plan::{Line, Plan, Voice};
use dma_film::rng::Rng;
use dma_film::sound::{self, SR};
use std::path::Path;
use std::process::Command;

fn tone(seconds: f64, sr: u32, f: f64) -> Vec<f32> {
    let n = (seconds * sr as f64).round() as usize;
    (0..n)
        .map(|i| (0.3 * (2.0 * std::f64::consts::PI * f * i as f64 / sr as f64).sin()) as f32)
        .collect()
}

fn bursts(sr: u32, spec: &[(f64, f64)], seconds: f64) -> Vec<f32> {
    let mut x = vec![0f32; (seconds * sr as f64) as usize];
    for &(a, b) in spec {
        let t = tone(b - a, sr, 150.0 + 40.0 * a);
        let i = (a * sr as f64) as usize;
        let k = t.len().min(x.len().saturating_sub(i));
        x[i..i + k].copy_from_slice(&t[..k]);
    }
    x
}

fn pcm(x: &[f32], sr: u32) -> Pcm {
    Pcm {
        sr,
        x: x.iter()
            .map(|v| (v.clamp(-1.0, 1.0) * 32767.0) as i16)
            .collect(),
    }
}

/// A line of syllable bursts, `secs` long, drawn from `rng`.
fn line_audio(rng: &mut Rng, sr: u32, secs: f64) -> Vec<f32> {
    let (mut spec, mut t) = (vec![], 0.07);
    while t < secs - 0.4 {
        let d = rng.uniform(0.15, 0.5);
        spec.push((t, t + d));
        t += d + rng.uniform(0.12, 0.35);
    }
    bursts(sr, &spec, secs)
}

fn have(cmd: &str) -> bool {
    Command::new(cmd).arg("-version").output().is_ok()
}

fn json(p: &Path, v: serde_json::Value) {
    std::fs::write(p, v.to_string()).unwrap();
}

#[test]
fn a_ten_line_date_renders_to_a_file_ffprobe_accepts() {
    if !have("ffmpeg") || !have("ffprobe") {
        eprintln!("skipped: no ffmpeg");
        return;
    }
    let d = tmp("video");
    let ld = d.join("date/lines");
    std::fs::create_dir_all(&ld).unwrap();
    let mut rng = Rng::keyed("video-test");
    let mut turns = vec![];
    for i in 0..10usize {
        let speaker = if i % 2 == 0 { "ada" } else { "bram" };
        let secs = rng.uniform(1.2, 2.5);
        let mut m = serde_json::json!({"i": i, "speaker": speaker, "text": format!("Line {i} about the menu."),
            "action": if i == 3 { "nod" } else { "none" }, "seconds": secs, "words": [], "bilabials": []});
        if i % 4 == 2 {
            m["engine"] = "captions".into(); // a captioned line has no audio (13:4:2a)
        } else {
            let sr = if i % 3 == 0 { 44100 } else { SR };
            let x = line_audio(&mut rng, sr, secs);
            sound::write_wav(&ld.join(format!("{i:02}.wav")), &pcm(&x, sr).x, sr).unwrap();
        }
        json(&ld.join(format!("{i:02}.json")), m);
        turns.push(serde_json::json!({"speaker": speaker, "say": "x"}));
    }
    // a stale line of an older, longer transcript is ignored
    json(
        &ld.join("10.json"),
        serde_json::json!({"i": 10, "speaker": "ada", "text": "old", "seconds": 9.0}),
    );
    json(
        &d.join("date/transcript.json"),
        serde_json::json!({"turns": turns, "names": {"ada": "Ada", "bram": "Bram"}}),
    );
    let song = d.join("song.wav");
    sound::write_wav(&song, &pcm(&tone(4.0, 22050, 330.0), 22050).x, 22050).unwrap();

    let date = DateDir::load(&d.join("date")).unwrap();
    assert_eq!(date.lines.len(), 10);
    assert!(date.captions);
    let (_a, s, l, r) = art();
    let cap =
        dma_film::caption::font_path().map(|p| dma_film::caption::Captioner::load(&p).unwrap());
    let cpu = Cpu::new(
        Scene::load(&s).unwrap(),
        Character::load(&l).unwrap(),
        Character::load(&r).unwrap(),
        cap,
    )
    .unwrap();
    let out = d.join("date.mp4");
    let rep = dma_film::render::render(
        &date,
        &Backend::from_env(cpu).unwrap(),
        Some(&song),
        &d.join("work"),
        &out,
        None,
    )
    .unwrap();
    assert_eq!(rep.frames, (rep.seconds * 30.0) as u64);
    assert!(rep.seconds > 15.0, "{rep:?}");

    let probe = Command::new("ffprobe")
        .args(["-v", "error", "-count_frames", "-show_entries"])
        .args(["stream=codec_type,codec_name,width,height,pix_fmt,nb_read_frames:format=duration"])
        .args(["-of", "json"])
        .arg(&out)
        .output()
        .unwrap();
    assert!(
        probe.status.success(),
        "{}",
        String::from_utf8_lossy(&probe.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&probe.stdout).unwrap();
    let streams = v["streams"].as_array().unwrap();
    let video = streams.iter().find(|s| s["codec_type"] == "video").unwrap();
    let audio = streams.iter().find(|s| s["codec_type"] == "audio").unwrap();
    assert_eq!(video["codec_name"], "h264");
    assert_eq!(
        (video["width"].as_u64(), video["height"].as_u64()),
        (Some(1280), Some(720))
    );
    assert_eq!(video["pix_fmt"], "yuv420p");
    assert_eq!(
        video["nb_read_frames"]
            .as_str()
            .unwrap()
            .parse::<u64>()
            .unwrap(),
        rep.frames
    );
    assert_eq!(audio["codec_name"], "aac");
    let dur: f64 = v["format"]["duration"].as_str().unwrap().parse().unwrap();
    assert!(
        (dur - rep.seconds).abs() < 0.1,
        "{dur} against {}",
        rep.seconds
    );
    // faststart: the index comes before the media
    let b = std::fs::read(&out).unwrap();
    let at = |tag: &[u8]| b.windows(4).position(|w| w == tag).unwrap();
    assert!(at(b"moov") < at(b"mdat"));
    // segments of 2 s, the last as short as it must be (13:14:5a)
    let parts = dma_film::encode::segments(&d.join("work/segments")).unwrap();
    assert!(parts[0].ends_with("init.mp4"));
    assert_eq!(parts.len() - 1, rep.frames.div_ceil(60) as usize);
    let tl: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(d.join("work/timeline.json")).unwrap())
            .unwrap();
    assert_eq!(tl["lines"].as_array().unwrap().len(), 10);
    assert_eq!(tl["film_version"], dma_film::FILM_VERSION);
}

#[test]
fn mouths_never_lead_lag_or_drift_from_the_mix() {
    let mut rng = Rng::keyed("mouths");
    let mut plan = Plan::new(7, [false; 2], [false; 2], Default::default(), false);
    let mut audio = vec![];
    for i in 0..14usize {
        let sr = if i % 3 == 0 { 44100 } else { SR };
        let secs = rng.uniform(1.5, 4.0);
        let p = pcm(&line_audio(&mut rng, sr, secs), sr);
        audio.push(p.clone());
        plan.push(Line {
            i,
            speaker: (if i % 2 == 0 { "ada" } else { "bram" }).into(),
            text: "x".into(),
            seconds: secs,
            action: "none".into(),
            chunk: None,
            gap_before: None,
            voice: Some(Voice {
                pcm: p,
                chars: vec![],
                bilabials: vec![],
            }),
        })
        .unwrap();
    }
    plan.end();
    let seconds = plan.seconds().unwrap();
    assert!(
        plan.lines
            .iter()
            .all(|l| (l.start * 30.0 - (l.start * 30.0).round()).abs() < 1e-6),
        "lines start on a frame"
    );
    let lines: Vec<(f64, &Pcm)> = plan.lines.iter().map(|l| (l.start, &audio[l.i])).collect();
    let (mix, _) = sound::dialogue(seconds, &lines);
    let y: Vec<f32> = sound::pcm16(&mix)
        .iter()
        .map(|v| *v as f32 / 32768.0)
        .collect();
    let n = (seconds * 30.0) as usize;
    let loud: Vec<bool> = lipsync::levels(&y, SR, n, 30.0)
        .iter()
        .map(|d| *d > -30.0)
        .collect();
    let opened: Vec<bool> = (0..n)
        .map(|k| {
            plan.tracks
                .iter()
                .any(|tr| !matches!(tr.speaking(k as f64 / 30.0).unwrap_or('X'), 'X' | 'A'))
        })
        .collect();
    let mut near = vec![false; n];
    for e in 0..n - 1 {
        if loud[e] != loud[e + 1] {
            for v in near
                .iter_mut()
                .take((e + 2).min(n))
                .skip(e.saturating_sub(1))
            {
                *v = true;
            }
        }
    }
    for part in [0..n / 3, 2 * n / 3..n] {
        // no drift: the start and the end agree alike
        let ok = part
            .clone()
            .filter(|&k| opened[k] == loud[k] || near[k])
            .count();
        let share = ok as f64 / part.len() as f64;
        assert!(
            share > 0.99,
            "mouth and audio disagree on {:.1}% of frames",
            100.0 * (1.0 - share)
        );
    }
    // and no constant offset: moving the mouths a frame or two either way only matches worse
    let agree = |s: i64| {
        (0..n as i64)
            .filter(|&k| opened[(k - s).rem_euclid(n as i64) as usize] == loud[k as usize])
            .count()
    };
    // the first best shift, as Python's max over -3..3 picks it
    let scores: Vec<usize> = (-3..=3).map(agree).collect();
    let top = *scores.iter().max().unwrap();
    let best = (-3..=3i64)
        .zip(&scores)
        .find(|(_, v)| **v == top)
        .unwrap()
        .0;
    assert_eq!(best, 0, "{scores:?}");
}

fn rms(a: &[f32]) -> f64 {
    (a.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / a.len() as f64).sqrt()
}

#[test]
fn the_bed_sits_at_its_level_and_ducks_under_speech() {
    let sr = 8000u32;
    let song: Vec<f32> = (0..sr * 10)
        .map(|i| (i as f64 / sr as f64 * 2.0 * std::f64::consts::PI * 220.0).sin() as f32)
        .collect();
    let n = sr as usize * 25;
    let b = sound::bed(&song, n, sr, &[(5.0, 8.0)]);
    assert_eq!(b.len(), n);
    let at = |a: f64, z: f64| rms(&b[(a * sr as f64) as usize..(z * sr as f64) as usize]);
    let db = |v: f64| 20.0 * v.log10();
    assert!(at(6.0, 7.0) < at(12.0, 13.0) * 0.6, "ducked under speech");
    // between lines the song sits at about BED_DB (levelled over the whole bed, fades and duck included)
    assert!(
        (db(at(12.0, 13.0)) - sound::BED_DB as f64).abs() < 1.5,
        "{}",
        db(at(12.0, 13.0))
    );
    // and DUCK_DB lower under speech
    let duck = db(at(6.0, 7.0)) - db(at(12.0, 13.0));
    assert!((duck - sound::DUCK_DB as f64).abs() < 0.3, "{duck}");
    assert!(b[0].abs() < 1e-3 && b[n - 1].abs() < 1e-3);
    for k in [0usize, 5, 3000] {
        // empty, shorter than and exactly the crossfade (at 1 kHz)
        assert_eq!(sound::bed(&vec![1.0; k], 20_000, 1000, &[]).len(), 20_000);
    }
}

#[test]
fn resampling_keeps_the_tone_and_the_length() {
    let x = tone(1.0, 44100, 440.0);
    assert_eq!(sound::resample(&x, SR, SR), x);
    let y = sound::resample(&x, 44100, SR);
    assert_eq!(y.len(), 48000);
    let want = tone(1.0, SR, 440.0);
    let err = y[2000..46000]
        .iter()
        .zip(&want[2000..46000])
        .map(|(a, b)| (a - b).abs())
        .fold(0f32, f32::max);
    assert!(err < 1e-3, "{err}");
    // odd lengths and downsampling
    let z = sound::resample(&tone(0.5, SR, 300.0)[..23999], SR, 16000);
    assert_eq!(z.len(), 8000);
    assert!((rms(&z[1000..7000]) - 0.3 / 2f64.sqrt()).abs() < 1e-3);
}
