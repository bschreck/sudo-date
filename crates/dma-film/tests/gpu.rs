//! Implements 13:14:8b, 13:14:10j: `draw::Gpu` against `draw::Cpu` on made-up art. Every frame passes 13:14:8b's
//! gate against the CPU's picture, the boxes drawn are the CPU's, and frames drawn many at a time are the frames
//! drawn one by one. The GPU is whatever `wgpu` finds; `DMA_FILM_GPU=software` asks for the fallback adapter (Mesa's
//! lavapipe on Linux), so these run without a GPU. With no adapter at all they say so and pass, unless
//! `DMA_FILM_GPU_REQUIRED=1`.

#![allow(clippy::too_many_arguments)]

mod common;

use common::art;
use dma_film::atlas::{Character, Scene};
use dma_film::draw::{CaptionState, CharState, Cpu, FrameState, Gpu, H, W};

fn cpu(captions: bool) -> Cpu {
    let (_d, s, l, r) = art();
    let cap = if captions {
        dma_film::caption::font_path().map(|p| dma_film::caption::Captioner::load(&p).unwrap())
    } else {
        None
    };
    Cpu::new(
        Scene::load(&s).unwrap(),
        Character::load(&l).unwrap(),
        Character::load(&r).unwrap(),
        cap,
    )
    .unwrap()
}

fn gpu(captions: bool, slots: usize) -> Option<Gpu> {
    match Gpu::new(cpu(captions), slots) {
        Ok(g) => {
            eprintln!("drawing on {}", g.adapter);
            Some(g)
        }
        Err((_, e)) => {
            if std::env::var_os("DMA_FILM_GPU_REQUIRED").is_some() {
                panic!("no GPU: {e:#}");
            }
            eprintln!(
                "SKIPPED: no GPU adapter ({e:#}); DMA_FILM_GPU_REQUIRED=1 makes this a failure"
            );
            None
        }
    }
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

fn frame(a: CharState, b: CharState, caption: Option<(&str, &[&str])>) -> FrameState {
    FrameState {
        chars: [("ada".to_string(), a), ("bram".to_string(), b)]
            .into_iter()
            .collect(),
        caption: caption.map(|(n, l)| CaptionState {
            name: n.into(),
            lines: l.iter().map(|s| s.to_string()).collect(),
        }),
    }
}

fn states() -> Vec<FrameState> {
    let mut v = vec![
        frame(
            st("rest", 0.0, 0.0, 0.0, 0.0, [0.0, 0.0], 0.0, 0.0, "smile"),
            st("rest", 0.0, 0.0, 0.0, 0.0, [0.0, 0.0], 0.0, 0.0, "closed"),
            None,
        ),
        frame(
            st("rest", 2.4, 0.0031, -1.7, 1.2, [6.5, 0.0], 0.0, 9.0, "wide"),
            st("hold", -1.1, -0.002, 2.2, 0.4, [-6.5, 0.3], 0.45, 3.0, "O"),
            None,
        ),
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
            None,
        ),
        frame(
            st("mid", 0.0, 0.0, 0.0, 0.0, [2.25, 3.5], 1.0, 12.0, "small"),
            st("rest", 0.0, 0.0, 0.0, 0.0, [0.0, 0.0], 0.0, 0.0, "smile"),
            None,
        ),
    ];
    // a sweep of leans, breaths and head turns, as a date's frames move through them
    for k in 0..12 {
        let t = k as f64 / 11.0;
        v.push(frame(
            st(
                "rest",
                -3.0 + 6.0 * t,
                0.004 * (t * 6.0).sin(),
                4.0 * (t * 4.0).cos(),
                2.0 * t,
                [8.0 * t - 4.0, 2.0 - 4.0 * t],
                if k % 4 == 0 { 1.0 } else { 0.0 },
                12.0 * t,
                ["closed", "small", "wide", "O", "smile"][k % 5],
            ),
            st(
                ["rest", "hold", "sip", "raise"][k % 4],
                3.0 - 6.0 * t,
                -0.003 * t,
                -3.5 * t,
                1.5 - t,
                [4.0 - 8.0 * t, 1.0],
                0.45 * (k % 2) as f64,
                3.0,
                ["O", "smile", "closed", "wide", "small"][k % 5],
            ),
            None,
        ));
    }
    v
}

/// 13:14:8b's gate on one frame (as `dma_studio.film.parity.measure`): mean difference, share within 12, the
/// largest 4-connected patch differing by more than 24, and pixels changed outside the boxes.
struct Gate {
    mean: f64,
    within12: f64,
    patch: usize,
    outside: usize,
    max: u8,
    differ: usize,
}

fn gate(a: &[u8], b: &[u8], boxes: &[[usize; 4]]) -> Gate {
    let m: Vec<u8> = a
        .as_chunks::<3>()
        .0
        .iter()
        .zip(b.as_chunks::<3>().0)
        .map(|(p, q)| (0..3).map(|k| p[k].abs_diff(q[k])).max().unwrap())
        .collect();
    let sum: u64 = a.iter().zip(b).map(|(&p, &q)| p.abs_diff(q) as u64).sum();
    let mut seen = vec![false; W * H];
    let mut patch = 0;
    for s in 0..W * H {
        if seen[s] || m[s] <= 24 {
            continue;
        }
        let mut stack = vec![s];
        seen[s] = true;
        let mut n = 0;
        while let Some(i) = stack.pop() {
            n += 1;
            let (x, y) = (i % W, i / W);
            let mut push = |j: usize| {
                if !seen[j] && m[j] > 24 {
                    seen[j] = true;
                    stack.push(j);
                }
            };
            if x > 0 {
                push(i - 1);
            }
            if x + 1 < W {
                push(i + 1);
            }
            if y > 0 {
                push(i - W);
            }
            if y + 1 < H {
                push(i + W);
            }
        }
        patch = patch.max(n);
    }
    let inside = |x: usize, y: usize| {
        boxes
            .iter()
            .any(|r| x >= r[0] && x < r[2] && y >= r[1] && y < r[3])
    };
    let outside = (0..W * H)
        .filter(|&i| m[i] > 0 && !inside(i % W, i / W))
        .count();
    Gate {
        mean: sum as f64 / a.len() as f64,
        within12: m.iter().filter(|&&v| v <= 12).count() as f64 / m.len() as f64,
        patch,
        outside,
        max: *m.iter().max().unwrap(),
        differ: m.iter().filter(|&&v| v > 0).count(),
    }
}

#[test]
fn gpu_frames_pass_the_gate_against_the_cpu() {
    let Some(g) = gpu(true, 3) else { return };
    let c = cpu(true);
    let mut sts = states();
    if dma_film::caption::font_path().is_some() {
        sts.push(frame(
            st("rest", 1.0, 0.0, 1.0, 0.0, [1.0, 0.0], 0.0, 0.0, "wide"),
            st("rest", 0.0, 0.0, 0.0, 0.0, [0.0, 0.0], 0.0, 0.0, "closed"),
            Some((
                "Ada",
                &["Hello there, I like the candle.", "Do you come here often?"],
            )),
        ));
    }
    let drawn = g.draw_many(&sts).unwrap();
    let (mut worst_mean, mut worst_within, mut worst_patch, mut most) = (0f64, 1f64, 0, 0usize);
    for (k, (s, (px, boxes))) in sts.iter().zip(&drawn).enumerate() {
        let (want, want_boxes) = c.draw(s).unwrap();
        assert_eq!(
            boxes, &want_boxes,
            "frame {k}: the boxes drawn are the CPU's"
        );
        let r = gate(&want, px, &want_boxes);
        eprintln!(
            "frame {k}: mean {:.4}, within 12 {:.4}%, patch {}, max {}, {} px differ, {} outside",
            r.mean,
            r.within12 * 100.0,
            r.patch,
            r.max,
            r.differ,
            r.outside
        );
        assert!(r.mean <= 1.0, "frame {k}: mean {}", r.mean);
        assert!(r.within12 >= 0.999, "frame {k}: within 12 {}", r.within12);
        assert!(r.patch <= 40, "frame {k}: a patch of {} px", r.patch);
        assert_eq!(r.outside, 0, "frame {k}: pixels changed outside the boxes");
        worst_mean = worst_mean.max(r.mean);
        worst_within = worst_within.min(r.within12);
        worst_patch = worst_patch.max(r.patch);
        most = most.max(r.differ);
    }
    eprintln!(
        "{} frames: mean at most {worst_mean:.4}, within 12 at least {:.4}%, patch at most {worst_patch}, at most {most} px differ",
        sts.len(),
        worst_within * 100.0
    );
}

#[test]
fn frames_in_flight_are_the_frames_drawn_alone() {
    let Some(g) = gpu(false, 2) else { return };
    let sts = states();
    // more frames than slots, in an order that reuses every slot with another pose
    let order: Vec<FrameState> = (0..sts.len() * 2)
        .map(|i| sts[(i * 7) % sts.len()].clone())
        .collect();
    let many = g.draw_many(&order).unwrap();
    for (s, d) in order.iter().zip(&many) {
        assert_eq!(&g.draw(s).unwrap(), d);
    }
}
