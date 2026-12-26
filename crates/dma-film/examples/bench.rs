//! Implements 13:14:7c, 13:14:10j: how fast a date's frames are drawn, with no encoder: `cargo run --release -p
//! dma-film --example bench -- DATE_DIR --scene PACK --left ATLAS --right ATLAS [--frames N]` draws the first N
//! frames of the date (all by default) with the backend `DMA_FILM_BACKEND` names, and prints frames a second.

use anyhow::{Result, anyhow};
use dma_film::atlas::{Character, Scene};
use dma_film::date::DateDir;
use dma_film::draw::{Backend, Cpu};
use dma_film::encode::FPS;
use std::path::PathBuf;
use std::time::Instant;

fn main() -> Result<()> {
    let mut a: Vec<String> = std::env::args().skip(1).collect();
    let mut opt = |n: &str| -> Option<String> {
        let i = a.iter().position(|x| x == n)?;
        let v = a.get(i + 1).cloned();
        a.drain(i..(i + 2).min(a.len()));
        v
    };
    let need = |v: Option<String>, n: &str| v.ok_or_else(|| anyhow!("{n} is required"));
    let scene = need(opt("--scene"), "--scene")?;
    let left = need(opt("--left"), "--left")?;
    let right = need(opt("--right"), "--right")?;
    let frames = opt("--frames").map(|s| s.parse::<u64>()).transpose()?;
    let dir = PathBuf::from(a.first().ok_or_else(|| anyhow!("DATE_DIR is required"))?);
    let date = DateDir::load(&dir)?;
    let cap = if date.captions {
        dma_film::caption::font_path()
            .map(|p| dma_film::caption::Captioner::load(&p))
            .transpose()?
    } else {
        None
    };
    let back = Backend::from_env(Cpu::new(
        Scene::load(&PathBuf::from(scene))?,
        Character::load(&PathBuf::from(left))?,
        Character::load(&PathBuf::from(right))?,
        cap,
    )?)?;
    let plan = dma_film::render::plan(&date, &back)?;
    let [l, r] = back.cast();
    let has_l = |p: &str| l.poses.contains_key(p);
    let has_r = |p: &str| r.poses.contains_key(p);
    let total = (plan.seconds().unwrap_or(0.0) * FPS as f64) as u64;
    let n = frames.map_or(total, |f| f.min(total));
    let t0 = Instant::now();
    let mut i = 0;
    let mut bytes = 0usize;
    while i < n {
        let b = (i + back.batch() as u64).min(n);
        let states: Vec<_> = (i..b)
            .map(|k| plan.state(k as f64 / FPS as f64, [&has_l, &has_r]))
            .collect();
        bytes += back
            .draw_many(&states)?
            .iter()
            .map(|d| d.0.len())
            .sum::<usize>();
        i = b;
    }
    let s = t0.elapsed().as_secs_f64();
    if let Backend::Gpu(g) = &back {
        let [prep, submit, wait, read] = g.times();
        println!(
            "  faces and boxes {prep:.1} s, recording {submit:.1} s, waiting for the GPU {wait:.1} s, reading back {read:.1} s"
        );
    }
    println!(
        "{n} frames on {} in {s:.1} s: {:.1} frames a second ({} MB drawn)",
        back.name(),
        n as f64 / s,
        bytes >> 20
    );
    Ok(())
}
