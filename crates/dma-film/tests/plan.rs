//! Implements 13:14:8d, 13:14:10c: the performance without art, keys or network. `life` and `lipsync` give what
//! the Python functions wrote for the same inputs (`tests/fixtures`, from `python -m dma_studio.film.fixtures`);
//! the timeline keeps `render.build`'s rules (ported from `studio/tests/test_date.py`); and every frame before a
//! horizon is the same whether the later lines are known or not, for every prefix of a 40-line date (13:14:4b).

use dma_film::life::{self, Life};
use dma_film::lipsync::{self, Pcm};
use dma_film::plan::{self, FPS, Line, Plan, SWAP, Voice};
use serde_json::Value;
use std::path::Path;

fn fixture(name: &str) -> Value {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap()
}

fn pcm() -> Pcm {
    Pcm::read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/line.wav")).unwrap()
}

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

fn close(a: f64, b: f64, tol: f64, what: &str) {
    assert!(
        (a - b).abs() <= tol * (1.0 + b.abs()),
        "{what}: {a} against {b}"
    );
}

#[test]
fn life_matches_the_python() {
    let d = fixture("life.json");
    let l = &d["life"];
    let lf = Life {
        seed: l["seed"].as_i64().unwrap(),
        hz: f(&l["hz"]),
        phase: f(&l["phase"]),
    };
    let emph: Vec<(f64, f64)> = d["emph"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (f(&e[0]), f(&e[1])))
        .collect();
    let nods: Vec<f64> = d["nods"].as_array().unwrap().iter().map(f).collect();
    for r in d["noise"].as_array().unwrap() {
        close(life::noise(f(&r[0]), 99), f(&r[1]), 1e-12, "noise");
    }
    for r in d["drift"].as_array().unwrap() {
        close(life::drift(f(&r[0]), 17, 0.12), f(&r[1]), 1e-12, "drift");
    }
    for r in d["breath"].as_array().unwrap() {
        close(life::breath(f(&r[0]), &lf), f(&r[1]), 1e-12, "breath");
    }
    for r in d["reach"].as_array().unwrap() {
        close(life::reach(f(&r[0])), f(&r[1]), 1e-12, "reach");
        close(life::chest(f(&r[0])), f(&r[2]), 1e-12, "chest");
    }
    for r in d["settle"].as_array().unwrap() {
        close(life::settle(f(&r[0])), f(&r[1]), 1e-12, "settle");
    }
    for r in d["motion"].as_array().unwrap() {
        let t = f(&r[0]);
        let m = life::motion(
            t,
            &lf,
            0.5 + 0.5 * t.sin(),
            1.6 * (t / 3.0).cos(),
            [0.3, -0.4],
            0.7,
            &emph,
            &nods,
            (t % 1.3) - 0.2,
        );
        for (k, v) in [m.lean, m.lift, m.head_tilt, m.head_drop]
            .into_iter()
            .enumerate()
        {
            close(v, f(&r[k + 1]), 1e-11, &format!("motion {k} at {t}"));
        }
    }
}

#[test]
fn lipsync_matches_the_python() {
    let d = fixture("lipsync.json");
    let p = pcm();
    let x = p.float();
    let words: Vec<(String, f64, f64)> = d["words"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| (w[0].as_str().unwrap().to_string(), f(&w[1]), f(&w[2])))
        .collect();
    let want_db: Vec<f64> = d["levels"].as_array().unwrap().iter().map(f).collect();
    let db = lipsync::levels(&x, p.sr, want_db.len(), FPS);
    for (a, b) in db.iter().zip(&want_db) {
        close(*a, *b, 1e-9, "level");
    }
    for (a, b) in lipsync::openness(&db)
        .iter()
        .zip(d["openness"].as_array().unwrap())
    {
        close(*a, f(b), 1e-9, "openness");
    }
    let bil = lipsync::bilabial_times(&x, p.sr, d["text"].as_str().unwrap(), &words, 30.0);
    let want: Vec<(f64, String)> = d["bilabials"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| (f(&b[0]), b[1].as_str().unwrap().to_string()))
        .collect();
    assert_eq!(bil, want);
    let chars = lipsync::chars_from_words(&words);
    let times: Vec<f64> = bil.iter().map(|b| b.0).collect();
    let got: String = lipsync::shapes(&x, p.sr, &chars, &times, 2.0)
        .into_iter()
        .map(|s| s.1)
        .collect();
    assert_eq!(got, d["shapes"].as_str().unwrap());
    let st = lipsync::stresses(&p, 2.0);
    let want: Vec<f64> = d["stresses"].as_array().unwrap().iter().map(f).collect();
    assert_eq!(st.len(), want.len());
    for (a, b) in st.iter().zip(&want) {
        close(*a, *b, 1e-12, "stress");
    }
}

const ACTS: [&str; 7] = ["none", "gesture", "sip", "nod", "laugh", "lean_in", "none"];

/// A 40-line date: both speakers, every action, captioned lines and voiced ones (the fixture's audio), some lines
/// in one voiced stretch with their own pauses, a few lines by the same speaker twice in a row.
fn lines() -> Vec<Line> {
    let p = pcm();
    let words: Vec<(String, f64, f64)> = fixture("lipsync.json")["words"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| (w[0].as_str().unwrap().to_string(), f(&w[1]), f(&w[2])))
        .collect();
    let voice = Voice {
        pcm: p.clone(),
        chars: lipsync::chars_from_words(&words),
        bilabials: vec![0.14, 0.53, 1.24],
    };
    (0..40)
        .map(|i| {
            let speaker = if i % 7 == 3 || i % 2 == 0 {
                "ada"
            } else {
                "bram"
            };
            let voiced = i % 3 == 1 || (24..28).contains(&i);
            let seconds = if voiced {
                p.x.len() as f64 / p.sr as f64
            } else {
                1.4 + (i * 37 % 61) as f64 / 10.0
            };
            Line {
                i,
                speaker: speaker.into(),
                text: format!("Line {i} says a few words about the weather and the menu tonight."),
                seconds,
                action: ACTS[i % ACTS.len()].into(),
                chunk: voiced.then_some((i / 6) as i64),
                gap_before: voiced.then_some(0.2 + (i % 4) as f64 * 0.1),
                voice: voiced.then(|| voice.clone()),
            }
        })
        .collect()
}

fn all(_: &str) -> bool {
    true
}

fn plan_of(ls: &[Line]) -> Plan {
    let mut p = Plan::new(
        7,
        [true, true],
        [true, true],
        ["Ada".into(), String::new()],
        true,
    );
    for l in ls {
        p.push(l.clone()).unwrap();
    }
    p
}

#[test]
fn every_frame_before_a_horizon_is_final() {
    let ls = lines();
    let full = {
        let mut p = plan_of(&ls);
        p.end();
        p
    };
    let n = (full.seconds().unwrap() * FPS) as usize;
    let want: Vec<_> = (0..n)
        .map(|i| full.state(i as f64 / FPS, [&all, &all]))
        .collect();
    let mut p = Plan::new(
        7,
        [true, true],
        [true, true],
        ["Ada".into(), String::new()],
        true,
    );
    let mut checked = 0;
    for l in &ls {
        p.push(l.clone()).unwrap();
        let h = p.horizon();
        for (i, w) in want.iter().enumerate() {
            let t = i as f64 / FPS;
            if t >= h {
                break;
            }
            assert_eq!(
                &p.state(t, [&all, &all]),
                w,
                "frame {i} differs after line {}",
                l.i
            );
            checked += 1;
        }
    }
    assert!(checked > 40 * 100, "{checked} frame checks");
}

#[test]
fn the_timeline_keeps_the_rules() {
    let ls = lines();
    let mut p = plan_of(&ls);
    p.end();
    let starts: Vec<f64> = p.lines.iter().map(|l| l.start).collect();
    assert_eq!(starts[0], plan::LEAD_IN);
    for w in p.lines.windows(2) {
        assert!(w[1].start >= w[0].end + 0.15 - 1e-9, "turns never overlap");
        assert!(
            (w[1].start * FPS - (w[1].start * FPS).round()).abs() < 1e-6,
            "a line starts on a frame"
        );
    }
    // inside one voiced stretch the voices' own pause is kept (5:4:21i)
    let (a, b) = (&p.lines[24], &p.lines[25]);
    assert!(ls[24].chunk.is_some() && ls[24].chunk == ls[25].chunk);
    assert!(b.start - a.end <= ls[25].gap_before.unwrap() + 1.0 / FPS + 1e-9);
    for (slot, tr) in p.tracks.iter().enumerate() {
        // pose changes are ones the drawings have, and a sip only ever follows a hold
        for w in tr.sched.windows(2) {
            let pair = (w[0].1.as_str(), w[1].1.as_str());
            assert!(
                matches!(
                    pair,
                    ("rest", "hold")
                        | ("hold", "sip")
                        | ("sip", "hold")
                        | ("hold", "rest")
                        | ("rest", "raise")
                        | ("raise", "rest")
                ) || pair.0 == pair.1,
                "{pair:?}"
            );
        }
        // never speaks with the mug at the lips
        for (s, e, _) in &tr.speech {
            for w in tr.sched.windows(2) {
                if w[0].1 == "sip" {
                    assert!(*e <= w[0].0 - SWAP || *s >= w[1].0);
                }
            }
        }
        // the head moves on the first stress of a line, then at most every EMPH_GAP; nods are seconds apart
        for (s, e, _) in &tr.speech {
            let ts: Vec<f64> = tr
                .emph
                .iter()
                .map(|x| x.0)
                .filter(|t| s <= t && t <= e)
                .collect();
            assert!(ts.windows(2).all(|w| w[1] - w[0] >= life::EMPH_GAP - 1e-9));
        }
        assert!(tr.nods.windows(2).all(|w| w[1] - w[0] >= life::NOD_GAP));
        let moves: Vec<f64> = tr
            .shift
            .keys
            .windows(2)
            .filter(|w| w[0].1 != w[1].1)
            .map(|w| w[0].0)
            .collect();
        assert!(moves.len() > 100);
        assert!(
            moves.windows(2).all(
                |w| (life::SHIFT_EVERY.0 - 1e-9..=life::SHIFT_EVERY.1).contains(&(w[1] - w[0]))
            )
        );
        assert!(tr.sched.iter().any(|x| x.1 == "sip"), "slot {slot} sips");
        assert!(
            tr.sched.iter().any(|x| x.1 == "raise"),
            "slot {slot} gestures"
        );
    }
    let (a, b) = (&p.tracks[0].life, &p.tracks[1].life);
    assert!(a.hz != b.hz && a.seed != b.seed);
    assert_eq!(
        plan_of(&ls).tracks[0].life,
        *a,
        "the same date always moves the same way"
    );
    // a speaker's mouth moves while it speaks, and a caption names it
    let l0 = &p.lines[0];
    let st = p.state(l0.start + 0.5, [&all, &all]);
    assert_eq!(st.caption.as_ref().unwrap().name, "Ada");
    let st = p.state(p.lines[1].start + 0.5, [&all, &all]);
    assert_eq!(st.caption.as_ref().unwrap().name, "Bram");
    assert_eq!(
        p.seconds().unwrap(),
        p.lines.last().unwrap().end + plan::TAIL
    );
}

#[test]
fn only_those_with_the_drawings_sip_or_gesture() {
    let ls = lines();
    let mut p = Plan::new(
        7,
        [false, true],
        [true, false],
        [String::new(), String::new()],
        false,
    );
    for l in &ls {
        p.push(l.clone()).unwrap();
    }
    assert!(
        !p.tracks[0].sched.iter().any(|x| x.1 == "sip"),
        "a character without a sip drawing cradles its mug"
    );
    assert!(p.tracks[0].sched.iter().any(|x| x.1 == "hold"));
    assert!(!p.tracks[1].sched.iter().any(|x| x.1 == "raise"));
    let st = p.state(p.lines[0].start + 0.5, [&all, &all]);
    assert!(st.caption.is_none());
}

#[test]
fn an_in_between_is_shown_only_where_drawn() {
    let has_mid = |p: &str| p == "mid";
    let none = |_: &str| false;
    assert_eq!(plan::shown(&has_mid, "rest", "raise", 0.5), "mid");
    assert_eq!(plan::shown(&none, "rest", "raise", 0.5), "raise");
    assert_eq!(plan::shown(&none, "rest", "raise", 0.4), "rest");
    assert_eq!(plan::shown(&has_mid, "hold", "sip", 0.5), "sip");
}
