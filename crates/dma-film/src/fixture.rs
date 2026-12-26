//! Implements 13:14:8b, 13:14:8d, 13:14:10m: small made-up art (and a fake ElevenLabs, `fake_elevenlabs`) for
//! tests, drawn in code so nothing is committed but the expected frames' digests: a scene pack (a gradient plate, a
//! shade band, an elliptical table, a candle) and a character atlas (a body, a lap, a front layer, a sip layer, a
//! head with two eyes, lids, brows and five mouths) in the baker's layout (`atlas.json` and raw cells), which
//! `atlas` then loads like any other.

/// The 2x canvas (13:14:2a).
const CW: usize = 2560;
const CH: usize = 1440;
use anyhow::Result;
use serde_json::{Value, json};
use std::path::Path;

fn put(
    dir: &Path,
    cells: &mut serde_json::Map<String, Value>,
    name: &str,
    x: i32,
    y: i32,
    w: usize,
    h: usize,
    c: usize,
    px: &[u8],
) {
    std::fs::write(dir.join("cells").join(format!("{name}.raw")), px).unwrap();
    cells.insert(name.into(), json!({"x": x, "y": y, "w": w, "h": h, "c": c}));
}

fn rgba(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 4]) -> Vec<u8> {
    let mut v = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            v.extend_from_slice(&f(x, y));
        }
    }
    v
}

fn ellipse(w: usize, h: usize) -> Vec<u8> {
    // a filled ellipse in [1, 1 + w] x [1, 1 + h] on a (w + 3) x (h + 3) mask, like the baker's
    let (cx, cy, rx, ry) = (
        1.0 + w as f64 / 2.0,
        1.0 + h as f64 / 2.0,
        w as f64 / 2.0 + 0.5,
        h as f64 / 2.0 + 0.5,
    );
    let mut v = vec![0u8; (w + 3) * (h + 3)];
    for y in 0..h + 3 {
        for x in 0..w + 3 {
            let (dx, dy) = (
                (x as f64 + 0.5 - cx - 0.5) / rx,
                (y as f64 + 0.5 - cy - 0.5) / ry,
            );
            if dx * dx + dy * dy <= 1.0 {
                v[y * (w + 3) + x] = 255;
            }
        }
    }
    v
}

/// A made-up scene pack in `dir`.
pub fn scene(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir.join("cells"))?;
    let (w, h) = (CW, CH);
    let mut bg = Vec::with_capacity(w * h * 3);
    let mut uk = Vec::with_capacity(w * h * 12);
    let mut table = vec![0u8; w * h * 4];
    let mut candle = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            bg.extend_from_slice(&[
                (60 + x * 120 / w) as u8,
                (90 + y * 100 / h) as u8,
                ((x + y) % 7 * 20 + 40) as u8,
            ]);
            for c in 0..3 {
                let k = if y > 1200 {
                    (0.6f32 + 0.0002 * (x % 1000) as f32) * [1.0f32, 0.95, 0.9][c]
                } else {
                    1.0
                };
                uk.extend_from_slice(&k.to_le_bytes());
            }
            let (dx, dy) = ((x as f64 - 1280.0) / 924.0, (y as f64 - 1164.0) / 120.0);
            let i = (y * w + x) * 4;
            if dx * dx + dy * dy <= 1.0 {
                let edge = dx * dx + dy * dy > 0.97;
                table[i..i + 4].copy_from_slice(&if edge {
                    [40, 39, 40, 255]
                } else {
                    [170, 120, 80, 255]
                });
            }
            if (1250..1310).contains(&x) && (980..1130).contains(&y) {
                candle[i..i + 4].copy_from_slice(&[
                    240,
                    228,
                    204,
                    if !(1256..=1303).contains(&x) {
                        128
                    } else {
                        255
                    },
                ]);
            }
        }
    }
    std::fs::write(dir.join("cells/bg.raw"), &bg)?;
    std::fs::write(dir.join("cells/under_k.raw"), &uk)?;
    std::fs::write(dir.join("cells/table.raw"), &table)?;
    std::fs::write(dir.join("cells/candle.raw"), &candle)?;
    std::fs::write(
        dir.join("scene.json"),
        serde_json::to_vec_pretty(
            &json!({"atlas_version": crate::atlas::ATLAS_VERSION, "kind": "scene", "slug": "test",
            "key": "test-0", "size": [w, h], "rim_rgb": [255, 176, 104], "rim_from": [640, 470], "music": [0],
            "candle": "drawn", "table_material": "wood"}),
        )?,
    )?;
    Ok(())
}

/// A made-up character atlas for `slot` (0 the left seat, 1 the right) in `dir`.
pub fn character(dir: &Path, slot: usize) -> Result<()> {
    std::fs::create_dir_all(dir.join("cells"))?;
    let mut cells = serde_json::Map::new();
    let (dw, dh) = (600usize, 1100usize);
    let coat = if slot == 0 {
        [200, 120, 40]
    } else {
        [70, 110, 150]
    };
    let mut poses = serde_json::Map::new();
    let mut lines = serde_json::Map::new();
    for (k, pose) in ["rest", "hold", "sip", "raise", "mid"].iter().enumerate() {
        // the body: a rounded torso with an outline, above the band line at y 800
        let (bx, by, bw, bh) = (120, 380, 360, 440);
        let body = rgba(bw, bh, |x, y| {
            let (u, v) = (x as f64 / bw as f64 - 0.5, y as f64 / bh as f64);
            let inside = u.abs() < 0.46 - 0.1 * (1.0 - v).powi(3) && y > 2 && y < bh - 2;
            let edge = u.abs() > 0.42 - 0.1 * (1.0 - v).powi(3);
            if !inside {
                [coat[0], coat[1], coat[2], 0]
            } else if edge {
                [44, 44, 44, 255]
            } else {
                [coat[0], coat[1] + (k as u8) * 8, coat[2], 255]
            }
        });
        put(
            dir,
            &mut cells,
            &format!("{pose}_body"),
            bx,
            by,
            bw,
            bh,
            4,
            &body,
        );
        let lap = rgba(bw - 40, 300, |x, _| {
            if x < 9 || x > bw - 50 {
                [44, 44, 44, 255]
            } else {
                [coat[0], coat[1], coat[2], 255]
            }
        });
        put(
            dir,
            &mut cells,
            &format!("{pose}_lap"),
            bx + 20,
            780,
            bw - 40,
            300,
            4,
            &lap,
        );
        let fw = 140;
        let front = rgba(fw, 90, |x, y| {
            let (u, v) = (x as f64 / fw as f64 - 0.5, y as f64 / 90.0 - 0.5);
            if u * u + v * v < 0.2 {
                if u * u + v * v > 0.16 {
                    [40, 39, 40, 255]
                } else {
                    [240, 232, 214, 255]
                }
            } else {
                [0; 4]
            }
        });
        let fx = if *pose == "hold" { 300 } else { 360 };
        put(
            dir,
            &mut cells,
            &format!("{pose}_front"),
            fx,
            790,
            fw,
            90,
            4,
            &front,
        );
        let mut layers = json!({"body": format!("{pose}_body"), "lap": format!("{pose}_lap"), "front": format!("{pose}_front")});
        if *pose == "sip" {
            let over = rgba(100, 120, |x, y| {
                if (x as i32 - 50).pow(2) + (y as i32 - 60).pow(2) < 2200 {
                    [240, 232, 214, 255]
                } else {
                    [0; 4]
                }
            });
            put(
                dir,
                &mut cells,
                "sip_over_head",
                260,
                300,
                100,
                120,
                4,
                &over,
            );
            layers["over_head"] = json!("sip_over_head");
        }
        poses.insert(pose.to_string(), layers);
        lines.insert(pose.to_string(), json!([0.0, 800.0]));
    }
    // the head with eyes and mouth blank
    let (hx, hy, hw, hh) = (150i32, 80i32, 300usize, 330usize);
    let skin = [238u8, 196, 170];
    let head = rgba(hw, hh, |x, y| {
        let (u, v) = (x as f64 / hw as f64 - 0.5, y as f64 / hh as f64 - 0.5);
        let r = u * u + v * v;
        if r < 0.2 {
            if r > 0.18 {
                [40, 39, 40, 255]
            } else if v < -0.25 {
                [120, 70, 40, 255]
            } else {
                [skin[0], skin[1], skin[2], 255]
            }
        } else {
            [skin[0], skin[1], skin[2], 0]
        }
    });
    put(dir, &mut cells, "head", hx, hy, hw, hh, 4, &head);
    let mut eyes = Vec::new();
    for (k, ex) in [220i32, 320].iter().enumerate() {
        let (ew, eh) = (60usize, 40usize);
        let hull: Vec<u8> = (0..ew * eh)
            .map(|i| {
                let (u, v) = (
                    (i % ew) as f64 / ew as f64 - 0.5,
                    (i / ew) as f64 / eh as f64 - 0.5,
                );
                if u * u + v * v < 0.2 { 255 } else { 0 }
            })
            .collect();
        put(
            dir,
            &mut cells,
            &format!("face_eye{k}_hull"),
            0,
            0,
            ew,
            eh,
            1,
            &hull,
        );
        let mut lids = serde_json::Map::new();
        for lv in [0.45f64, 0.6, 1.0] {
            let yl = (eh as f64 * lv) as usize;
            let lid = rgba(ew, eh, |x, y| {
                let on = hull[y * ew + x] != 0;
                if on && y <= yl {
                    [skin[0], skin[1], skin[2], 255]
                } else if y == yl + 1 && x > 2 && x < ew - 2 {
                    [40, 39, 40, 255]
                } else {
                    [0; 4]
                }
            });
            let name = format!("face_eye{k}_lid{lv}");
            put(dir, &mut cells, &name, 0, 0, ew, eh, 4, &lid);
            lids.insert(format!("{lv}"), json!(name));
        }
        eyes.push(json!({"box": [ex, 180, ex + ew as i32, 180 + eh as i32], "center": [*ex as f64 + 30.3, 200.4], "r": 9.6,
            "hull": format!("face_eye{k}_hull"), "lids": lids}));
    }
    let mut ellipses = serde_json::Map::new();
    for w in 0..40 {
        for h in 0..40 {
            if (17..=22).contains(&w) && (18..=23).contains(&h)
                || (1..=6).contains(&w) && (1..=6).contains(&h)
            {
                let name = format!("ellipse_{w}x{h}");
                put(
                    dir,
                    &mut cells,
                    &name,
                    -1,
                    -1,
                    w + 3,
                    h + 3,
                    1,
                    &ellipse(w, h),
                );
                ellipses.insert(format!("{w}x{h}"), json!(name));
            }
        }
    }
    let mut brows = Vec::new();
    for (k, bx) in [215i32, 318].iter().enumerate() {
        let spr = rgba(66, 14, |x, y| {
            if y > 3 && y < 11 && x > 2 && x < 63 {
                [60, 40, 30, 255]
            } else {
                [0; 4]
            }
        });
        put(
            dir,
            &mut cells,
            &format!("face_brow{k}"),
            0,
            0,
            66,
            14,
            4,
            &spr,
        );
        brows.push(json!({"cell": format!("face_brow{k}"), "x": bx, "y": 150}));
    }
    let mut mouths = serde_json::Map::new();
    for (k, m) in ["closed", "small", "wide", "O", "smile"].iter().enumerate() {
        let (mw, mh) = (40 + 10 * k, 8 + 6 * k);
        let px = rgba(mw, mh, |x, y| {
            if y < 3 || (k > 0 && (x + y) % 3 == 0) {
                [96, 40, 42, 255]
            } else if k == 0 {
                [0; 4]
            } else {
                [40, 39, 40, 255]
            }
        });
        let name = format!("face_mouth_{m}");
        put(
            dir,
            &mut cells,
            &name,
            300 - mw as i32 / 2,
            300,
            mw,
            mh,
            4,
            &px,
        );
        mouths.insert(m.to_string(), json!(name));
    }
    let (x_at, nb_chin) = if slot == 0 {
        ([300.0, 470.0], [300.0, 400.0])
    } else {
        ([300.0, 810.0], [300.0, 400.0])
    };
    let meta = json!({
        "atlas_version": crate::atlas::ATLAS_VERSION, "kind": "character", "name": format!("test{slot}"),
        "key": format!("test-{slot}"), "facing": if slot == 0 { "right" } else { "left" }, "slot": slot,
        "scale": 0.6, "band_to": 548.0, "x_at": x_at, "nb_chin": nb_chin, "lines": lines, "size": [dw, dh],
        "head": {"cell": "head", "size": [dw, 900]}, "poses": poses, "sip": true, "raise": true, "eyes": eyes,
        "brows": brows, "mouths": mouths, "skin": skin, "lash": slot == 0, "ellipses": ellipses, "cells": cells,
    });
    std::fs::write(dir.join("atlas.json"), serde_json::to_vec_pretty(&meta)?)?;
    Ok(())
}

/// What the fake ElevenLabs of `fake_elevenlabs` was asked: each request's URL and body.
pub type FakeCalls = std::sync::Arc<std::sync::Mutex<Vec<(String, Value)>>>;

/// A fake ElevenLabs for tests without network or key (13:14:1h, 13:14:10m): Text to Dialogue answers each input
/// with `SPOKEN` s of a tone and a pause of `PAUSE` s, its characters spread over the tone and its voice segment
/// covering it, as mp3 at 44.1 kHz in base64 as the API sends it; a line alone (`speak`) is answered the same way.
pub fn fake_elevenlabs(calls: FakeCalls) -> crate::voice::ElevenLabs {
    let mut api = crate::voice::ElevenLabs::new("test-key".into());
    api.http = Box::new(FakeElevenLabs { calls });
    api
}

struct FakeElevenLabs {
    calls: FakeCalls,
}

const SPOKEN: f64 = 1.6;
const PAUSE: f64 = 0.75;

impl crate::voice::Http for FakeElevenLabs {
    fn post(&self, url: &str, _key: &str, body: &Value) -> Result<crate::voice::Reply> {
        self.calls
            .lock()
            .unwrap()
            .push((url.to_string(), body.clone()));
        let texts: Vec<String> = if url.contains("text-to-dialogue") {
            body["inputs"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|i| i["text"].as_str().unwrap_or("").to_string())
                .collect()
        } else {
            vec![body["text"].as_str().unwrap_or("").to_string()]
        };
        let sr = crate::voice::SR;
        let total = 0.1 + texts.len() as f64 * (SPOKEN + PAUSE);
        let mut x = vec![0f32; (total * sr as f64) as usize];
        let (mut chars, mut st, mut en, mut segs) = (vec![], vec![], vec![], vec![]);
        for (k, t) in texts.iter().enumerate() {
            let a = 0.1 + k as f64 * (SPOKEN + PAUSE);
            let i0 = (a * sr as f64) as usize;
            for i in 0..(SPOKEN * sr as f64) as usize {
                let f = 150.0 + 40.0 * k as f64;
                x[i0 + i] =
                    (0.3 * (2.0 * std::f64::consts::PI * f * i as f64 / sr as f64).sin()) as f32;
            }
            let lo = chars.len();
            let cs: Vec<char> = t.chars().collect();
            let n = cs.len().max(1) as f64;
            let b = a + SPOKEN - 0.15;
            for (j, c) in cs.iter().enumerate() {
                chars.push(c.to_string());
                st.push(a + (b - a) * j as f64 / n);
                en.push(a + (b - a) * (j + 1) as f64 / n);
            }
            let start = if k == 0 { 0.0 } else { a - PAUSE };
            segs.push(json!({"voice_id": "v", "dialogue_input_index": k, "character_start_index": lo,
                "character_end_index": chars.len(), "start_time_seconds": start, "end_time_seconds": b}));
        }
        let d = std::env::temp_dir().join(format!(
            "dma-film-fake-11labs-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&d)?;
        let (wav, mp3) = (d.join("a.wav"), d.join("a.mp3"));
        crate::sound::write_wav(&wav, &crate::sound::pcm16(&x), sr)?;
        let ok = std::process::Command::new("ffmpeg")
            .args(["-loglevel", "error", "-y", "-i"])
            .arg(&wav)
            .args(["-ar", "44100", "-c:a", "libmp3lame", "-b:a", "128k"])
            .arg(&mp3)
            .status()?
            .success();
        anyhow::ensure!(ok, "ffmpeg could not make the fake speech");
        use base64::Engine;
        let audio = base64::engine::general_purpose::STANDARD.encode(std::fs::read(&mp3)?);
        let _ = std::fs::remove_dir_all(&d);
        let al = json!({"characters": chars, "character_start_times_seconds": st,
            "character_end_times_seconds": en});
        let v = json!({"audio_base64": audio, "alignment": al, "voice_segments": segs});
        let cost: usize = texts.iter().map(|t| t.chars().count()).sum();
        Ok(crate::voice::Reply {
            status: 200,
            request_id: Some(format!("fake-{}", self.calls.lock().unwrap().len())),
            character_cost: Some(cost as u64),
            body: serde_json::to_vec(&v)?,
        })
    }
}
