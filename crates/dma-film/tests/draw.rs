//! Implements 14:2:1x, 13:14:8b, 13:14:10a, 13:14:10b: `draw::Cpu` on made-up art. Its frames are exact to the byte
//! (their SHA-256 digests are kept in `tests/frames.expected`; `DMA_FILM_BLESS=1` writes them again after a change
//! that is meant), and only the figures' and the caption's boxes are drawn.

#![allow(clippy::too_many_arguments)]

mod common;

use common::art;
use dma_film::atlas::{Character, Scene};
use dma_film::draw::{CaptionState, CharState, Cpu, FrameState, H, W};
use sha2::{Digest, Sha256};
use std::path::Path;

fn cpu() -> Cpu {
    let (_d, s, l, r) = art();
    Cpu::new(
        Scene::load(&s).unwrap(),
        Character::load(&l).unwrap(),
        Character::load(&r).unwrap(),
        None,
    )
    .unwrap()
}

fn st(
    pose: &str,
    lean: f64,
    lift: f64,
    rot: f64,
    drop: f64,
    look: [f64; 2],
    lid: f64,
    brow: f64,
    mouth: &str,
) -> CharState {
    CharState {
        pose: pose.into(),
        lean,
        lift,
        rot,
        drop,
        look,
        lid,
        brow,
        mouth: mouth.into(),
    }
}

fn frame(a: CharState, b: CharState) -> FrameState {
    FrameState {
        chars: [("ada".to_string(), a), ("bram".to_string(), b)]
            .into_iter()
            .collect(),
        caption: None,
    }
}

fn states() -> Vec<(&'static str, FrameState)> {
    vec![
        (
            "rest",
            frame(
                st("rest", 0.0, 0.0, 0.0, 0.0, [0.0, 0.0], 0.0, 0.0, "smile"),
                st("rest", 0.0, 0.0, 0.0, 0.0, [0.0, 0.0], 0.0, 0.0, "closed"),
            ),
        ),
        (
            "bent",
            frame(
                st("rest", 2.4, 0.0031, -1.7, 1.2, [6.5, 0.0], 0.0, 9.0, "wide"),
                st("hold", -1.1, -0.002, 2.2, 0.4, [-6.5, 0.3], 0.45, 3.0, "O"),
            ),
        ),
        (
            "sip",
            frame(
                st("sip", 0.8, 0.001, 0.5, 0.0, [4.0, 12.0], 0.6, 0.0, "closed"),
                st(
                    "raise",
                    -0.3,
                    0.0,
                    0.0,
                    3.2,
                    [-3.0, -7.0],
                    1.0,
                    4.5,
                    "small",
                ),
            ),
        ),
        (
            "mid",
            frame(
                st("mid", 0.0, 0.0, 0.0, 0.0, [2.25, 3.5], 1.0, 12.0, "small"),
                st("rest", 0.0, 0.0, 0.0, 0.0, [0.0, 0.0], 0.0, 0.0, "smile"),
            ),
        ),
    ]
}

fn digest(px: &[u8]) -> String {
    Sha256::digest(px)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn frames_are_exact_to_the_byte() {
    let c = cpu();
    let got: Vec<String> = states()
        .iter()
        .map(|(n, s)| format!("{n} {}", digest(&c.frame(s).unwrap())))
        .collect();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/frames.expected");
    if std::env::var_os("DMA_FILM_BLESS").is_some() {
        std::fs::write(&path, got.join("\n") + "\n").unwrap();
    }
    let want =
        std::fs::read_to_string(&path).expect("tests/frames.expected (DMA_FILM_BLESS=1 writes it)");
    assert_eq!(got, want.lines().map(String::from).collect::<Vec<_>>());
}

#[test]
fn only_the_figures_box_is_drawn() {
    let c = cpu();
    let all = states();
    let (a, ba) = c.draw(&all[0].1).unwrap();
    let (b, bb) = c.draw(&all[1].1).unwrap();
    assert_ne!(a, b, "a bent figure is drawn differently");
    let inside = |x: usize, y: usize, bx: &[[usize; 4]]| {
        bx.iter()
            .any(|r| x >= r[0] && x < r[2] && y >= r[1] && y < r[3])
    };
    let mut changed_outside = 0;
    for y in 0..H {
        for x in 0..W {
            let i = (y * W + x) * 3;
            if a[i..i + 3] != b[i..i + 3] && !inside(x, y, &ba) && !inside(x, y, &bb) {
                changed_outside += 1;
            }
        }
    }
    assert_eq!(changed_outside, 0);
    assert_eq!(
        c.frame(&all[1].1).unwrap(),
        b,
        "the same state draws the same picture"
    );
}

#[test]
fn a_missing_pose_or_mouth_is_an_error_not_a_guess() {
    let c = cpu();
    let mut s = states()[0].1.clone();
    s.chars.get_mut("ada").unwrap().pose = "dance".into();
    assert!(c.frame(&s).is_err());
    let mut s = states()[0].1.clone();
    s.chars.get_mut("bram").unwrap().mouth = "grin".into();
    assert!(c.frame(&s).is_err());
}

#[test]
fn a_caption_panel_is_drawn_inside_its_box() {
    let Some(font) = dma_film::caption::font_path() else {
        return;
    };
    let (_a, s, l, r) = art();
    let cap = dma_film::caption::Captioner::load(&font).unwrap();
    let c = Cpu::new(
        Scene::load(&s).unwrap(),
        Character::load(&l).unwrap(),
        Character::load(&r).unwrap(),
        Some(cap),
    )
    .unwrap();
    let mut st = states()[0].1.clone();
    let plain = c.frame(&st).unwrap();
    st.caption = Some(CaptionState {
        name: "Ada".into(),
        lines: vec!["Hello there.".into(), "Snow!".into()],
    });
    let (px, boxes) = c.draw(&st).unwrap();
    assert_eq!(boxes.len(), 2);
    let [x0, y0, x1, y1] = boxes[1];
    assert_eq!((x0, x1, y1), (140, 1141, 693));
    let mut diff_in = 0;
    for y in 0..H {
        for x in 0..W {
            let i = (y * W + x) * 3;
            if px[i..i + 3] != plain[i..i + 3] {
                assert!(
                    x >= x0 && x < x1 && y >= y0 && y < y1,
                    "changed outside the panel at {x},{y}"
                );
                diff_in += 1;
            }
        }
    }
    assert!(diff_in > 1000);
}

/// 14:2:1x: a confessional clip draws one seat's figure alone; the other seat's side is the bare scene.
#[test]
fn solo_draws_only_its_seat() {
    let st = states()[0].1.clone();
    let both = cpu().frame(&st).unwrap();
    let left = cpu().solo(Some(0)).frame(&st).unwrap();
    let right = cpu().solo(Some(1)).frame(&st).unwrap();
    let third = |px: &[u8], from: usize, to: usize| -> Vec<u8> {
        (0..H).flat_map(|y| px[(y * W + from) * 3..(y * W + to) * 3].to_vec()).collect()
    };
    let (a, b) = (W / 3, W - W / 3);
    // each solo frame keeps its own seat's side exactly and loses the other seat's figure
    assert_eq!(third(&left, 0, a), third(&both, 0, a));
    assert_eq!(third(&right, b, W), third(&both, b, W));
    assert_ne!(third(&left, b, W), third(&both, b, W));
    assert_ne!(third(&right, 0, a), third(&both, 0, a));
    // a seat past the two is ignored: both are drawn
    assert_eq!(cpu().solo(Some(2)).frame(&st).unwrap(), both);
}
