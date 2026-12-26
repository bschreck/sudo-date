//! Implements 13:14:1a, 13:14:8a, 13:14:7k, 13:14:10q, 13:14:10r, 13:14:10s: the `dma-film` program.
//!
//!   dma-film states FILE --scene PACK --left ATLAS --right ATLAS --out DIR [--frames A:B] [--threads N]
//!       draws the frame states `python -m dma_studio.date.render DATE --dump-states FILE` wrote, one PNG a frame
//!       (`NNNNNN.png`, the frame's number), for `python -m dma_studio.film.parity` to compare (13:14:8a).
//!
//!   dma-film render DATE_DIR --scene PACK --left ATLAS --right ATLAS [--song FILE] [--out FILE] [--work DIR]
//!                   [--seconds S] [--threads N]
//!       draws the prepared date's whole video (13:14:10d): `DATE_DIR/film.mp4` unless --out, its segments, sound
//!       and `timeline.json` under --work (default `DATE_DIR/film`); prints what it measured as JSON.
//!
//!   dma-film work [--poll] [--once] [--root DIR]
//!       the film worker (13:14:7k): with `DMA_FILM_TICKET` claims that date's job; with `--poll` and
//!       `DMA_WORKER_TOKEN` takes jobs until none waits (or one, with --once). `DMA_SERVER_URL` is the server;
//!       `ELEVENLABS_API_KEY`, when set, voices what is not yet kept. Prints what each try measured as JSON.
//!
//!   dma-film kit measure DIR [--pack]
//!       measures the kit drawings in DIR as `dma_studio.kit.measure` (13:14:10q): writes DIR/kit.json (and with
//!       --pack DIR/kit.zip); a rejected kit prints `rejected: REASON` and exits 2.
//!
//!   dma-film kit bake DIR OUT
//!       bakes the measured kit in DIR as `dma_studio.film.bake` (13:14:10r): OUT-right (the left seat) and OUT-left.
//!
//!   dma-film kit work [--drain] [--once] [--root DIR] [--work WORK]
//!       the Rust kit worker (13:14:10s): claims the Rust worker's character jobs, draws them through fal.ai, measures,
//!       uploads, bakes and publishes their atlases. `DMA_SERVER_URL`, `DMA_WORKER_TOKEN`, `DMA_SECRET_FAL_API_KEY`;
//!       `DMA_GCS_BUCKET` for the style reference and the atlases, `DMA_LEDGER_BUCKET` for the shared spend ledger.
//!
//!   dma-film kit build OUT --work WORK (--design IMAGE [--describe TEXT] | --describe TEXT [--reference PHOTO]) [--seed N]
//!       one kit drawn, measured and packed into OUT as `python -m dma_studio.kit.build` (exit 2 when rejected).
//!
//!   Both draw with the backend `DMA_FILM_BACKEND` names (`cpu`, the default, or `gpu`; 13:14:1f, 13:14:10j).

use anyhow::{Context, Result, anyhow, bail};
use dma_film::atlas::{Character, Scene};
use dma_film::caption::{Captioner, font_path};
use dma_film::date::DateDir;
use dma_film::draw::{Backend, Cpu, FrameState, H, W};
use rayon::prelude::*;
use std::io::BufRead;
use std::path::PathBuf;
use std::time::Instant;

struct Args(Vec<String>);

impl Args {
    fn opt(&mut self, name: &str) -> Option<String> {
        let i = self.0.iter().position(|a| a == name)?;
        let v = self.0.get(i + 1).cloned();
        self.0.drain(i..(i + 2).min(self.0.len()));
        v
    }

    fn need(&mut self, name: &str) -> Result<String> {
        self.opt(name).ok_or_else(|| anyhow!("{name} is required"))
    }
}

fn load(scene: &str, left: &str, right: &str, captions: bool) -> Result<Backend> {
    let t0 = Instant::now();
    let (sc, (l, r)) = rayon::join(
        || Scene::load(&PathBuf::from(scene)),
        || {
            rayon::join(
                || Character::load(&PathBuf::from(left)),
                || Character::load(&PathBuf::from(right)),
            )
        },
    );
    let (sc, l, r) = (sc?, l?, r?);
    eprintln!(
        "  art: scene {} and atlases {} ({:.0} MB) and {} ({:.0} MB) loaded in {:.1} s",
        sc.slug,
        l.name,
        l.bytes() as f64 / 1e6,
        r.name,
        r.bytes() as f64 / 1e6,
        t0.elapsed().as_secs_f64()
    );
    let cap = if captions {
        Some(Captioner::load(&font_path().ok_or_else(|| {
            anyhow!("no caption font found (DMA_FILM_FONT)")
        })?)?)
    } else {
        None
    };
    let t1 = Instant::now();
    let back = Backend::from_env(Cpu::new(sc, l, r, cap)?)?;
    eprintln!(
        "  prepared in {:.1} s, drawing on {}",
        t1.elapsed().as_secs_f64(),
        back.name()
    );
    Ok(back)
}

fn states(mut a: Args) -> Result<()> {
    let scene = a.need("--scene")?;
    let left = a.need("--left")?;
    let right = a.need("--right")?;
    let out = PathBuf::from(a.need("--out")?);
    let frames = a.opt("--frames");
    if let Some(t) = a.opt("--threads") {
        rayon::ThreadPoolBuilder::new()
            .num_threads(t.parse()?)
            .build_global()?;
    }
    let file =
        a.0.first()
            .cloned()
            .ok_or_else(|| anyhow!("the states FILE is required"))?;
    let f = std::io::BufReader::new(
        std::fs::File::open(&file).with_context(|| format!("no states file {file}"))?,
    );
    let mut lines = f.lines();
    let header: serde_json::Value =
        serde_json::from_str(&lines.next().ok_or_else(|| anyhow!("empty states file"))??)?;
    let (a0, b0) = match frames {
        Some(s) => {
            let (x, y) = s
                .split_once(':')
                .ok_or_else(|| anyhow!("--frames is A:B"))?;
            (x.parse::<i64>()?, y.parse::<i64>()?)
        }
        None => (i64::MIN, i64::MAX),
    };
    let mut todo: Vec<(i64, FrameState)> = Vec::new();
    for l in lines {
        let v: serde_json::Value = serde_json::from_str(&l?)?;
        let i = v["frame"]
            .as_i64()
            .ok_or_else(|| anyhow!("a state without a frame number"))?;
        if i >= a0 && i < b0 {
            todo.push((i, serde_json::from_value(v)?));
        }
    }
    let captions = header["captions"].as_bool().unwrap_or(false);
    let back = load(&scene, &left, &right, captions)?;
    std::fs::create_dir_all(&out)?;
    let t0 = Instant::now();
    let sts: Vec<FrameState> = todo.iter().map(|(_, s)| s.clone()).collect();
    let mut drawn = Vec::with_capacity(sts.len());
    for c in sts.chunks(back.batch()) {
        drawn.extend(back.draw_many(c)?);
    }
    let boxes = todo
        .par_iter()
        .zip(drawn)
        .map(|((i, _), (px, boxes))| -> Result<String> {
            let img = image::RgbImage::from_raw(W as u32, H as u32, px)
                .ok_or_else(|| anyhow!("bad frame size"))?;
            img.save(out.join(format!("{i:06}.png")))?;
            Ok(
                serde_json::json!({"frame": i, "figures": boxes.first(), "caption": boxes.get(1)})
                    .to_string(),
            )
        })
        .collect::<Result<Vec<_>>>()?;
    std::fs::write(out.join("boxes.jsonl"), boxes.join("\n") + "\n")?;
    let s = t0.elapsed().as_secs_f64();
    eprintln!(
        "  drew {} frames in {:.1} s ({:.1} frames a second, PNG writing included)",
        todo.len(),
        s,
        todo.len() as f64 / s
    );
    Ok(())
}

fn render(mut a: Args) -> Result<()> {
    let scene = a.need("--scene")?;
    let left = a.need("--left")?;
    let right = a.need("--right")?;
    let song = a.opt("--song").map(PathBuf::from);
    let out = a.opt("--out").map(PathBuf::from);
    let work = a.opt("--work").map(PathBuf::from);
    let seconds = a.opt("--seconds").map(|s| s.parse::<f64>()).transpose()?;
    if let Some(t) = a.opt("--threads") {
        rayon::ThreadPoolBuilder::new()
            .num_threads(t.parse()?)
            .build_global()?;
    }
    let dir = PathBuf::from(
        a.0.first()
            .ok_or_else(|| anyhow!("the DATE_DIR is required"))?,
    );
    let t0 = Instant::now();
    let date = DateDir::load(&dir)?;
    let back = load(&scene, &left, &right, date.captions)?;
    let work = work.unwrap_or_else(|| dir.join("film"));
    std::fs::create_dir_all(&work)?;
    let out = out.unwrap_or_else(|| dir.join("film.mp4"));
    let rep = dma_film::render::render(&date, &back, song.as_deref(), &work, &out, seconds)?;
    let mut v = serde_json::to_value(&rep)?;
    v["total_s"] = serde_json::json!(t0.elapsed().as_secs_f64());
    v["threads"] = serde_json::json!(rayon::current_num_threads());
    v["out"] = serde_json::json!(out);
    eprintln!(
        "  drew and encoded {} frames ({:.0} s of video) in {:.1} s: {:.1} frames a second",
        rep.frames, rep.seconds, rep.draw_s, rep.fps
    );
    println!("{v}");
    Ok(())
}

/// What an atlas or scene pack holds and its size in memory (13:14:3e), as JSON.
fn atlas(a: Args) -> Result<()> {
    let p = PathBuf::from(
        a.0.first()
            .ok_or_else(|| anyhow!("usage: dma-film atlas PATH"))?,
    );
    let t0 = Instant::now();
    let v = match Character::load(&p) {
        Ok(c) => {
            let mut poses: Vec<&String> = c.poses.keys().collect();
            poses.sort();
            serde_json::json!({"kind": "character", "name": c.name, "key": c.key, "facing": c.facing, "poses": poses,
                "sip": c.sip, "raise": c.raise, "mb": c.bytes() as f64 / 1e6})
        }
        Err(_) => {
            let s = Scene::load(&p)?;
            serde_json::json!({"kind": "scene", "slug": s.slug, "key": s.key,
                "mb": (s.bg.len() + s.under_k.len() * 4 + s.table.px.len() + s.candle.px.len()) as f64 / 1e6})
        }
    };
    let mut v = v;
    v["load_s"] = serde_json::json!(t0.elapsed().as_secs_f64());
    println!("{v}");
    Ok(())
}

/// 13:14:7k: `dma-film work`.
fn work(mut a: Args) -> Result<()> {
    let poll = a.0.iter().any(|x| x == "--poll");
    let once = a.0.iter().any(|x| x == "--once");
    let root = PathBuf::from(
        a.opt("--root")
            .unwrap_or_else(|| std::env::temp_dir().to_string_lossy().into()),
    );
    let url = std::env::var("DMA_SERVER_URL").context("DMA_SERVER_URL is required")?;
    let bearer = if poll {
        std::env::var("DMA_WORKER_TOKEN").context("--poll needs DMA_WORKER_TOKEN")?
    } else {
        std::env::var("DMA_FILM_TICKET").context("DMA_FILM_TICKET is required (or --poll)")?
    };
    let srv = dma_film::work::Server::new(&url, &bearer);
    let api = dma_film::voice::ElevenLabs::from_env();
    if !poll {
        // A ticket names one date: its one try.
        if !dma_film::work::once(&srv, &root, api.as_ref())? {
            eprintln!("nothing to draw for this ticket");
        }
        return Ok(());
    }
    let mut failed = false;
    loop {
        match dma_film::work::once(&srv, &root, api.as_ref()) {
            Ok(true) if !once => continue,
            Ok(_) => break,
            Err(_) if !once => failed = true,
            Err(e) => return Err(e),
        }
    }
    if failed {
        bail!("a try failed (reported to the server)");
    }
    Ok(())
}

/// The value after `flag` in `v`, taken out of it.
fn take_opt(v: &mut Vec<String>, flag: &str) -> Option<String> {
    let i = v.iter().position(|x| x == flag)?;
    if i + 1 >= v.len() {
        return None;
    }
    let val = v.remove(i + 1);
    v.remove(i);
    Some(val)
}

fn kit(mut a: Args) -> Result<()> {
    if a.0.first().is_some_and(|v| v == "work") {
        let mut v = a.0[1..].to_vec();
        let root = take_opt(&mut v, "--root")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp/kits"));
        let work = take_opt(&mut v, "--work").map(PathBuf::from);
        let (once, drain) = (
            v.iter().any(|x| x == "--once"),
            v.iter().any(|x| x == "--drain"),
        );
        let w = dma_film::kit::work::Worker::from_env(&root, work.as_deref())?;
        std::process::exit(w.serve(once, drain));
    }
    if a.0.first().is_some_and(|v| v == "build") {
        let mut v = a.0[1..].to_vec();
        let work = take_opt(&mut v, "--work")
            .map(PathBuf::from)
            .ok_or_else(|| anyhow!("--work WORK is needed"))?;
        let design = take_opt(&mut v, "--design").map(PathBuf::from);
        let describe = take_opt(&mut v, "--describe");
        let reference = take_opt(&mut v, "--reference").map(PathBuf::from);
        let seed: i64 = take_opt(&mut v, "--seed")
            .map(|s| s.parse())
            .transpose()?
            .unwrap_or(9100);
        let [out] = v.as_slice() else {
            bail!(
                "usage: dma-film kit build OUT --work WORK (--design IMAGE [--describe TEXT] | --describe TEXT)"
            )
        };
        let painter = dma_film::kit::work::Painter::from_env()?;
        let style = work.join(dma_film::kit::work::STYLE_REF);
        match dma_film::kit::work::build(
            &painter,
            &PathBuf::from(out),
            &style,
            design.as_deref(),
            describe.as_deref(),
            reference.as_deref(),
            seed,
        ) {
            Ok(z) => {
                println!("{}", z.display());
                return Ok(());
            }
            Err(e) => match e.downcast_ref::<dma_film::kit::measure::Rejected>() {
                Some(r) => {
                    eprintln!("rejected: {r}");
                    std::process::exit(2)
                }
                None => return Err(e),
            },
        }
    }
    let pack = a.0.iter().any(|v| v == "--pack");
    a.0.retain(|v| v != "--pack");
    match a.0.as_slice() {
        [verb, dir] if verb == "measure" => {
            let dir = PathBuf::from(dir);
            match dma_film::kit::measure::write(&dir) {
                Ok(k) => {
                    if pack {
                        dma_film::kit::pack(&dir)?;
                    }
                    println!(
                        "kit: {} poses, dropped {}",
                        k["poses"].as_object().map_or(0, |o| o.len()),
                        k["dropped"]
                    );
                    Ok(())
                }
                Err(e) => match e.downcast_ref::<dma_film::kit::measure::Rejected>() {
                    Some(r) => {
                        println!("rejected: {r}");
                        std::process::exit(2)
                    }
                    None => Err(e),
                },
            }
        }
        [verb, dir, out] if verb == "bake" => {
            let t = std::time::Instant::now();
            let metas = dma_film::kit::bake::bake_kit(&PathBuf::from(dir), &PathBuf::from(out))?;
            for m in &metas {
                println!(
                    "atlas {} ({}): {} cells",
                    m["name"].as_str().unwrap_or(""),
                    m["facing"].as_str().unwrap_or(""),
                    m["cells"].as_object().map_or(0, |o| o.len())
                );
            }
            println!("baked in {:.1} s", t.elapsed().as_secs_f64());
            Ok(())
        }
        _ => bail!(
            "usage: dma-film kit measure DIR [--pack]\n       dma-film kit bake DIR OUT\n       dma-film kit work [--drain] [--once] [--root DIR] [--work WORK]\n       dma-film kit build OUT --work WORK (--design IMAGE [--describe TEXT] | --describe TEXT [--reference PHOTO]) [--seed N]"
        ),
    }
}

fn main() -> Result<()> {
    let mut argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.is_empty() {
        bail!(
            "usage: dma-film states FILE --scene PACK --left ATLAS --right ATLAS --out DIR [--frames A:B]\n       dma-film render DATE_DIR --scene PACK --left ATLAS --right ATLAS [--song FILE] [--out FILE]\n       dma-film atlas PATH\n       dma-film work [--poll] [--once] [--root DIR]"
        );
    }
    let cmd = argv.remove(0);
    match cmd.as_str() {
        "states" => states(Args(argv)),
        "atlas" => atlas(Args(argv)),
        "render" => render(Args(argv)),
        "work" => work(Args(argv)),
        "kit" => kit(Args(argv)),
        _ => bail!("unknown command {cmd}"),
    }
}
