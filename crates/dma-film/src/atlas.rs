//! Implements 13:14:3, 13:14:3a, 13:14:3c, 13:14:3d, 13:14:3g: loading baked art. A character atlas (one seat of
//! one kit or built-in rig) and a scene pack, each from a folder or from its `.tar.zst` as the bucket keeps it,
//! written by `python -m dma_studio.film.bake`.

use crate::cv::Rgba;
use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

/// The baker's layout this loader reads (13:14:3d); a pack of another version is refused.
pub const ATLAS_VERSION: &str = "atlas-1";

/// A folder's or an archive's files by their path inside it.
struct Files(HashMap<String, Vec<u8>>);

impl Files {
    fn open(p: &Path) -> Result<Files> {
        let mut m = HashMap::new();
        if p.is_dir() {
            for name in ["atlas.json", "scene.json"] {
                if let Ok(b) = std::fs::read(p.join(name)) {
                    m.insert(name.to_string(), b);
                }
            }
            for e in std::fs::read_dir(p.join("cells"))
                .with_context(|| format!("{} has no cells", p.display()))?
            {
                let e = e?;
                m.insert(
                    format!("cells/{}", e.file_name().to_string_lossy()),
                    std::fs::read(e.path())?,
                );
            }
        } else {
            let f =
                std::fs::File::open(p).with_context(|| format!("no atlas at {}", p.display()))?;
            let mut ar = tar::Archive::new(zstd::Decoder::new(f)?);
            for e in ar.entries()? {
                let mut e = e?;
                if !e.header().entry_type().is_file() {
                    continue;
                }
                let name = e
                    .path()?
                    .to_string_lossy()
                    .trim_start_matches("./")
                    .to_string();
                let mut b = Vec::with_capacity(e.size() as usize);
                e.read_to_end(&mut b)?;
                m.insert(name, b);
            }
        }
        Ok(Files(m))
    }

    fn take(&mut self, name: &str) -> Result<Vec<u8>> {
        self.0
            .remove(name)
            .ok_or_else(|| anyhow!("the atlas has no {name}"))
    }
}

#[derive(Deserialize, Clone)]
struct CellMeta {
    x: i32,
    y: i32,
    w: usize,
    h: usize,
    c: usize,
}

/// A one-channel cell (an eye's clip, an ellipse) placed at (`x`, `y`).
#[derive(Clone, Debug, Default)]
pub struct Mask {
    pub x: i32,
    pub y: i32,
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

impl Mask {
    #[inline]
    pub fn get(&self, x: i32, y: i32) -> bool {
        let (lx, ly) = (x - self.x, y - self.y);
        lx >= 0
            && ly >= 0
            && (lx as usize) < self.w
            && (ly as usize) < self.h
            && self.px[ly as usize * self.w + lx as usize] != 0
    }
}

struct Cells {
    index: HashMap<String, CellMeta>,
    files: Files,
}

impl Cells {
    fn rgba(&mut self, name: &str) -> Result<Rgba> {
        let m = self
            .index
            .get(name)
            .cloned()
            .ok_or_else(|| anyhow!("no cell {name}"))?;
        if m.c != 4 {
            bail!("cell {name} is not RGBA");
        }
        let px = self.files.take(&format!("cells/{name}.raw"))?;
        if px.len() != m.w * m.h * 4 {
            bail!("cell {name} has {} bytes, not {}", px.len(), m.w * m.h * 4);
        }
        Ok(Rgba {
            x: m.x,
            y: m.y,
            w: m.w,
            h: m.h,
            px,
        })
    }

    fn mask(&mut self, name: &str) -> Result<Mask> {
        let m = self
            .index
            .get(name)
            .cloned()
            .ok_or_else(|| anyhow!("no cell {name}"))?;
        let px = self.files.take(&format!("cells/{name}.raw"))?;
        if m.c != 1 || px.len() != m.w * m.h {
            bail!("cell {name} is not a mask of {}x{}", m.w, m.h);
        }
        Ok(Mask {
            x: m.x,
            y: m.y,
            w: m.w,
            h: m.h,
            px,
        })
    }
}

#[derive(Deserialize)]
struct EyeMeta {
    #[serde(rename = "box")]
    bx: [i32; 4],
    center: [f64; 2],
    r: f64,
    hull: String,
    lids: HashMap<String, String>,
}

#[derive(Deserialize)]
struct BrowMeta {
    cell: String,
    x: i32,
    y: i32,
}

#[derive(Deserialize)]
struct HeadMeta {
    cell: String,
    size: [usize; 2],
}

#[derive(Deserialize)]
struct AtlasMeta {
    atlas_version: String,
    kind: String,
    name: String,
    key: String,
    facing: String,
    slot: usize,
    scale: f64,
    band_to: f64,
    x_at: [f64; 2],
    nb_chin: [f64; 2],
    lines: HashMap<String, [f64; 2]>,
    size: [usize; 2],
    head: HeadMeta,
    poses: HashMap<String, HashMap<String, String>>,
    sip: bool,
    raise: bool,
    eyes: Vec<EyeMeta>,
    brows: Vec<BrowMeta>,
    mouths: HashMap<String, String>,
    skin: [u8; 3],
    lash: bool,
    ellipses: HashMap<String, String>,
    cells: HashMap<String, CellMeta>,
}

/// One pose drawing's layers, at drawing resolution where the drawing has them.
#[derive(Clone, Debug)]
pub struct Pose {
    pub body: Rgba,
    pub lap: Rgba,
    pub front: Rgba,
    pub over: Option<Rgba>,
    /// The band (table) line of this drawing, y = m x + b in drawing px.
    pub line: (f64, f64),
}

/// One eye: its box in the head, the clip the pupil is drawn inside, where the pupil sits at rest, its radius, and
/// the lowered lids (0.45, 0.6, 1.0) as cells of the eye's box.
#[derive(Clone, Debug)]
pub struct Eye {
    pub bx: [i32; 4],
    pub center: [f64; 2],
    pub r: f64,
    pub hull: Mask,
    pub lids: Vec<(f64, Rgba)>,
}

/// One seat's atlas of a character (13:14:3a).
#[derive(Clone, Debug)]
pub struct Character {
    pub name: String,
    pub key: String,
    pub facing: String,
    pub slot: usize,
    pub scale: f64,
    pub band_to: f64,
    pub x_at: [f64; 2],
    pub nb_chin: [f64; 2],
    pub size: [usize; 2],
    pub head: Rgba,
    pub head_size: [usize; 2],
    pub poses: HashMap<String, Pose>,
    pub sip: bool,
    pub raise: bool,
    pub eyes: Vec<Eye>,
    pub brows: Vec<(i32, i32, Rgba)>,
    pub mouths: HashMap<String, Rgba>,
    pub skin: [u8; 3],
    pub lash: bool,
    pub ellipses: HashMap<(usize, usize), Mask>,
}

impl Character {
    pub fn load(p: &Path) -> Result<Character> {
        let mut files = Files::open(p)?;
        let meta: AtlasMeta = serde_json::from_slice(&files.take("atlas.json")?)?;
        if meta.atlas_version != ATLAS_VERSION || meta.kind != "character" {
            bail!(
                "{} is a {} {} atlas; this renderer reads character {ATLAS_VERSION}",
                p.display(),
                meta.kind,
                meta.atlas_version
            );
        }
        let mut c = Cells {
            index: meta.cells,
            files,
        };
        let mut poses = HashMap::new();
        for (name, layers) in &meta.poses {
            let get = |c: &mut Cells, l: &str| -> Result<Option<Rgba>> {
                layers.get(l).map(|n| c.rgba(n)).transpose()
            };
            let line = meta
                .lines
                .get(name)
                .ok_or_else(|| anyhow!("pose {name} has no band line"))?;
            poses.insert(
                name.clone(),
                Pose {
                    body: get(&mut c, "body")?.ok_or_else(|| anyhow!("pose {name} has no body"))?,
                    lap: get(&mut c, "lap")?.unwrap_or_default(),
                    front: get(&mut c, "front")?.unwrap_or_default(),
                    over: get(&mut c, "over_head")?,
                    line: (line[0], line[1]),
                },
            );
        }
        let mut eyes = Vec::new();
        for e in &meta.eyes {
            let mut lids: Vec<(f64, Rgba)> = Vec::new();
            for (lv, n) in &e.lids {
                lids.push((lv.parse()?, c.rgba(n)?));
            }
            lids.sort_by(|a, b| a.0.total_cmp(&b.0));
            eyes.push(Eye {
                bx: e.bx,
                center: e.center,
                r: e.r,
                hull: c.mask(&e.hull)?,
                lids,
            });
        }
        let mut brows = Vec::new();
        for b in &meta.brows {
            brows.push((b.x, b.y, c.rgba(&b.cell)?));
        }
        let mut mouths = HashMap::new();
        for (k, n) in &meta.mouths {
            mouths.insert(k.clone(), c.rgba(n)?);
        }
        let mut ellipses = HashMap::new();
        for (k, n) in &meta.ellipses {
            let (w, h) = k
                .split_once('x')
                .ok_or_else(|| anyhow!("bad ellipse {k}"))?;
            ellipses.insert((w.parse()?, h.parse()?), c.mask(n)?);
        }
        Ok(Character {
            name: meta.name,
            key: meta.key,
            facing: meta.facing,
            slot: meta.slot,
            scale: meta.scale,
            band_to: meta.band_to,
            x_at: meta.x_at,
            nb_chin: meta.nb_chin,
            size: meta.size,
            head: c.rgba(&meta.head.cell)?,
            head_size: meta.head.size,
            poses,
            sip: meta.sip,
            raise: meta.raise,
            eyes,
            brows,
            mouths,
            skin: meta.skin,
            lash: meta.lash,
            ellipses,
        })
    }

    /// Bytes held in memory (13:14:3e).
    pub fn bytes(&self) -> usize {
        let r = |x: &Rgba| x.px.len();
        self.poses
            .values()
            .map(|p| r(&p.body) + r(&p.lap) + r(&p.front) + p.over.as_ref().map_or(0, r))
            .sum::<usize>()
            + r(&self.head)
            + self
                .eyes
                .iter()
                .map(|e| e.hull.px.len() + e.lids.iter().map(|l| r(&l.1)).sum::<usize>())
                .sum::<usize>()
            + self.mouths.values().map(r).sum::<usize>()
            + self.brows.iter().map(|b| r(&b.2)).sum::<usize>()
    }
}

#[derive(Deserialize)]
struct SceneMeta {
    atlas_version: String,
    kind: String,
    slug: String,
    key: String,
    size: [usize; 2],
    rim_rgb: [f64; 3],
    rim_from: [f64; 2],
    music: Vec<usize>,
}

/// A scene pack (13:14:3c): the 2x canvas's plate, the under-table shade per channel, the drawn table, the candle.
pub struct Scene {
    pub slug: String,
    pub key: String,
    pub w: usize,
    pub h: usize,
    pub bg: Vec<u8>,
    pub under_k: Vec<f32>,
    pub table: Rgba,
    pub candle: Rgba,
    pub rim_rgb: [f64; 3],
    pub rim_from: [f64; 2],
    pub music: Vec<usize>,
}

impl Scene {
    pub fn load(p: &Path) -> Result<Scene> {
        let mut f = Files::open(p)?;
        let m: SceneMeta = serde_json::from_slice(&f.take("scene.json")?)?;
        if m.atlas_version != ATLAS_VERSION || m.kind != "scene" {
            bail!(
                "{} is a {} {} pack; this renderer reads scene {ATLAS_VERSION}",
                p.display(),
                m.kind,
                m.atlas_version
            );
        }
        let [w, h] = m.size;
        let bg = f.take("cells/bg.raw")?;
        let uk = f.take("cells/under_k.raw")?;
        let table = f.take("cells/table.raw")?;
        let candle = f.take("cells/candle.raw")?;
        if bg.len() != w * h * 3
            || uk.len() != w * h * 12
            || table.len() != w * h * 4
            || candle.len() != w * h * 4
        {
            bail!("scene pack {} has cells of the wrong size", p.display());
        }
        let under_k = uk
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        Ok(Scene {
            slug: m.slug,
            key: m.key,
            w,
            h,
            bg,
            under_k,
            table: Rgba {
                x: 0,
                y: 0,
                w,
                h,
                px: table,
            },
            candle: Rgba {
                x: 0,
                y: 0,
                w,
                h,
                px: candle,
            },
            rim_rgb: m.rim_rgb,
            rim_from: m.rim_from,
            music: m.music,
        })
    }
}
