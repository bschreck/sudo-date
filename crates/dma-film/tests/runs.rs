//! Implements 13:14:5a, 13:14:10f: a date drawn in runs. Frames before a plan's horizon are the frames the whole
//! date's plan draws there, byte for byte, and runs encoded one at a time join, as they are, into one video whose
//! frames follow on without a gap or a repeat.

mod common;

use common::{art, tmp};
use dma_film::atlas::{Character, Scene};
use dma_film::draw::{Backend, Cpu};
use dma_film::encode::{FPS, GOP};
use dma_film::plan::Plan;
use dma_film::runs;
use dma_film::voice::{Turn, captioned_line};
use std::process::Command;

fn have(cmd: &str) -> bool {
    Command::new(cmd).arg("-version").output().is_ok()
}

fn turns() -> Vec<Turn> {
    let says = [
        "Hello! The snow is lovely tonight.",
        "It is. I keep watching it fall past the shelves.",
        "Do you come here often, or is this a first?",
        "A first. My human found it on a map of quiet places.",
        "Then we should come back when it rains.",
        "Deal. Goodbye for now!",
    ];
    says.iter()
        .enumerate()
        .map(|(i, s)| Turn {
            say: s.to_string(),
            tone: "warm".into(),
            action: if i == 2 { "nod" } else { "none" }.into(),
            slot: i % 2,
        })
        .collect()
}

fn plan(cpu: &Cpu, n: usize, ended: bool) -> Plan {
    let [l, r] = cpu.cast();
    let mut p = Plan::new(
        11,
        [l.sip, r.sip],
        [l.raise, r.raise],
        ["Ada".into(), "Bram".into()],
        true,
    );
    for (i, t) in turns().iter().take(n).enumerate() {
        p.push(captioned_line(t, i)).unwrap();
    }
    if ended {
        p.end();
    }
    p
}

#[test]
fn runs_drawn_as_the_date_goes_join_into_the_whole_video() {
    if !have("ffmpeg") {
        eprintln!("skipped: no ffmpeg");
        return;
    }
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
    // the backend DMA_FILM_BACKEND picks (13:14:10j), as the worker draws runs
    let back = Backend::from_env(cpu).unwrap();
    let cpu = back.cpu();
    let whole = plan(cpu, 6, true);
    let early = plan(cpu, 3, false);
    let cut = runs::run_end(&early, 0);
    assert!(cut > 0 && cut.is_multiple_of(GOP as u64), "{cut}");
    assert!(
        (cut as f64) <= early.horizon() * FPS as f64,
        "a run ends before the horizon"
    );
    // 13:14:4b: what was final at the horizon does not change when the rest of the date arrives.
    let [lc, rc] = cpu.cast();
    let has_l = |p: &str| lc.poses.contains_key(p);
    let has_r = |p: &str| rc.poses.contains_key(p);
    for f in [0, cut / 2, cut - 2, cut - 1] {
        let t = f as f64 / FPS as f64;
        let a = cpu.frame(&early.state(t, [&has_l, &has_r])).unwrap();
        let b = cpu.frame(&whole.state(t, [&has_l, &has_r])).unwrap();
        assert!(a == b, "frame {f} changed once later lines came");
    }

    let d = tmp("runs");
    let end = runs::run_end(&whole, cut);
    assert_eq!(end, (whole.seconds().unwrap() * FPS as f64) as u64);
    let one = runs::draw(&early, &back, 0, cut, &d.join("a"), 0, None, &mut |_, _| {
        Ok(())
    })
    .unwrap();
    let seq = runs::fragments_before([cut]);
    let two = runs::draw(
        &whole,
        &back,
        cut,
        end,
        &d.join("b"),
        seq,
        None,
        &mut |_, _| Ok(()),
    )
    .unwrap();
    assert_eq!(
        std::fs::read(&one.init).unwrap(),
        std::fs::read(&two.init).unwrap(),
        "every run writes the same init"
    );
    assert_eq!(one.body.file_name().unwrap(), "run-0000000.m4s");
    let wav = d.join("silence.wav");
    let secs = end as f64 / FPS as f64;
    let st = Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i"])
        .arg(format!("anullsrc=r=48000:cl=mono:d={secs}"))
        .arg(&wav)
        .status()
        .unwrap();
    assert!(st.success());
    let out = d.join("date.mp4");
    dma_film::encode::join(
        &[one.init.clone(), one.body.clone(), two.body.clone()],
        &wav,
        &out,
    )
    .unwrap();

    // Every frame once, in order, 1/30 s apart, and nothing the decoder complains about.
    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v",
            "-show_entries",
            "frame=pts_time",
        ])
        .args(["-of", "csv=p=0"])
        .arg(&out)
        .output()
        .unwrap();
    assert!(probe.status.success());
    let pts: Vec<f64> = String::from_utf8_lossy(&probe.stdout)
        .lines()
        .filter_map(|l| l.trim().trim_end_matches(',').parse().ok())
        .collect();
    assert_eq!(pts.len() as u64, end, "frames in the joined video");
    for (i, w) in pts.windows(2).enumerate() {
        assert!(
            (w[1] - w[0] - 1.0 / FPS as f64).abs() < 1e-3,
            "frame {i}: {} then {}",
            w[0],
            w[1]
        );
    }
    let errs = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(&out)
        .args(["-f", "null", "-"])
        .output()
        .unwrap();
    assert!(
        errs.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&errs.stderr)
    );
}

fn decode_sound(mp4: &std::path::Path) -> Vec<f32> {
    let o = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(mp4)
        .args([
            "-map", "0:a", "-f", "s16le", "-ac", "1", "-ar", "48000", "-",
        ])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    o.stdout
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| i16::from_le_bytes(*c) as f32 / 32768.0)
        .collect()
}

fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt()
}

const FRAME: u64 = (dma_film::sound::SR / 30) as u64;

/// Implements 13:15:6i, 13:15:6j: a voiced date's runs carry their own stretch of the sound, a stream's tail is a
/// run that ends off a segment, and the runs joined and copied are the whole date's mix, with no gap or click where
/// they meet.
#[test]
fn voiced_runs_carry_their_sound_and_join_into_the_whole_mix() {
    if !have("ffmpeg") {
        eprintln!("skipped: no ffmpeg");
        return;
    }
    use dma_film::lipsync::Pcm;
    use dma_film::sound::{Mix, PACKET, SR, packet_at};
    let (_a, s, l, r) = art();
    let cpu = Cpu::new(
        Scene::load(&s).unwrap(),
        Character::load(&l).unwrap(),
        Character::load(&r).unwrap(),
        None,
    )
    .unwrap();
    let back = Backend::from_env(cpu).unwrap();
    let cpu = back.cpu();
    let whole = plan(cpu, 6, true);
    let early = plan(cpu, 3, false);
    // a song of 7 s (so it loops, crossfaded) and a voice per line, both tones that AAC keeps well
    let song: Vec<f32> = (0..7 * SR as usize)
        .map(|i| {
            let t = i as f32 / SR as f32;
            0.5 * (2.0 * std::f32::consts::PI * 330.0 * t).sin() * (0.6 + 0.4 * (t * 1.3).sin())
        })
        .collect();
    let voice = |secs: f64, f: f32| Pcm {
        sr: 24000,
        x: (0..(secs * 24000.0) as usize)
            .map(|i| (9000.0 * (2.0 * std::f32::consts::PI * f * i as f32 / 24000.0).sin()) as i16)
            .collect(),
    };
    let add = |m: &mut Mix, p: &Plan| {
        for (k, l) in p.lines.iter().enumerate() {
            m.add_line(
                l.i,
                l.start,
                &voice(l.end - l.start, 180.0 + 30.0 * k as f32),
            );
        }
    };
    let mut mix = Mix::new(song);
    add(&mut mix, &early);
    let d = tmp("voiced-runs");
    // the first run to whole segments, then the tail to the horizon while the next line is awaited (13:15:6j)
    let cut = runs::run_end(&early, 0);
    let tail = runs::tail_end(&early);
    assert!(
        tail > cut && !tail.is_multiple_of(GOP as u64),
        "{cut} {tail}"
    );
    let none = &mut |_, _| Ok(());
    let one = runs::draw(&early, &back, 0, cut, &d.join("a"), 0, Some(&mix), none).unwrap();
    let seq = runs::fragments_before([cut]);
    let two = runs::draw(
        &early,
        &back,
        cut,
        tail,
        &d.join("b"),
        seq,
        Some(&mix),
        none,
    )
    .unwrap();
    // the rest of the date arrives, and it ends
    add(&mut mix, &whole);
    let end = runs::run_end(&whole, tail);
    mix.end_at(
        whole.seconds().unwrap(),
        (packet_at(tail) * PACKET) as usize,
    );
    let seq = runs::fragments_before([cut, tail - cut]);
    let three = runs::draw(
        &whole,
        &back,
        tail,
        end,
        &d.join("c"),
        seq,
        Some(&mix),
        none,
    )
    .unwrap();
    let inits: Vec<Vec<u8>> = [&one, &two, &three]
        .iter()
        .map(|x| std::fs::read(&x.init).unwrap())
        .collect();
    assert!(
        inits[0] == inits[1] && inits[1] == inits[2],
        "every voiced run writes the same init"
    );
    let out = d.join("date.mp4");
    dma_film::encode::join_copy(
        &[
            one.init.clone(),
            one.body.clone(),
            two.body.clone(),
            three.body.clone(),
        ],
        &out,
    )
    .unwrap();

    // every frame once, in order, from 0, with no B-frames
    let probe = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v"])
        .args([
            "-show_entries",
            "frame=pts_time,pict_type",
            "-of",
            "csv=p=0",
        ])
        .arg(&out)
        .output()
        .unwrap();
    let frames: Vec<(f64, String)> = String::from_utf8_lossy(&probe.stdout)
        .lines()
        .filter_map(|l| {
            let mut p = l.trim().trim_end_matches(',').split(',');
            Some((p.next()?.parse().ok()?, p.next()?.to_string()))
        })
        .collect();
    assert_eq!(frames.len() as u64, end, "frames in the joined video");
    assert!(
        frames.iter().all(|f| f.1 != "B"),
        "a voiced run has no B-frames"
    );
    for (i, w) in frames.windows(2).enumerate() {
        assert!(
            (w[1].0 - w[0].0 - 1.0 / FPS as f64).abs() < 1e-3,
            "frame {i}"
        );
    }
    assert!(
        frames[0].0.abs() < 1e-6,
        "the video starts at {}",
        frames[0].0
    );
    // the sound from the date's first sample to its last packet, on the video's timeline
    let got = decode_sound(&out);
    let n = (packet_at(end) * PACKET) as usize;
    assert!(
        got.len() + PACKET as usize >= n && got.len() <= n + PACKET as usize,
        "{} samples, {n} expected",
        got.len()
    );
    let want = mix.samples(0, got.len() as i64);
    let corr = |lag: i64| -> f64 {
        (48_000..240_000)
            .map(|i| got[i] as f64 * want[(i as i64 - lag) as usize] as f64)
            .sum()
    };
    let best = (-40..=40)
        .max_by(|a, b| corr(*a).total_cmp(&corr(*b)))
        .unwrap();
    assert_eq!(best, 0, "the sound is {best} samples off the video");
    let err: Vec<f32> = got.iter().zip(&want).map(|(a, b)| a - b).collect();
    let snr = 20.0 * (rms(&want) / rms(&err)).log10();
    assert!(snr > 20.0, "{snr:.1} dB from the mix");
    // where the runs meet: no gap and no click, the error no worse there than anywhere
    for f in [cut, tail] {
        let at = (f * FRAME) as usize;
        let (a, b) = (at - 2400, at + 2400);
        let e = rms(&err[a..b]);
        assert!(
            e < 0.25 * rms(&want[a..b]) + 1e-3,
            "at frame {f}: error {e:.4} against {:.4}",
            rms(&want[a..b])
        );
    }
    eprintln!(
        "voiced runs: {end} frames, {snr:.1} dB from the mix, runs meeting at {cut} and {tail}"
    );
}
