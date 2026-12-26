//! Implements 13:4:2a, 13:14:2d, 13:14:8e: the caption panel of a captioned date, drawn on the finished 1280x720
//! picture the way `render.caption` draws it (a rounded dark panel, the speaker's name, up to three lines of a
//! page), and the wrapping and paging of a line's text (`render.caption_pages`, `render.page_at`). The glyphs are
//! FreeType's, as Pillow's are: hinted outlines rendered in grey, the pen in 26.6 fixed point moved by each glyph's
//! hinted advance and the pair's kerning, each glyph's origin rounded to a whole pixel (13:14:8e).

use anyhow::{Context, Result, anyhow};
use freetype::face::{KerningMode, LoadFlag};
use freetype::{Face, Library, RenderMode};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Where the Python renderer looks for its caption font, in its order (`render._font`).
pub const FONTS: [&str; 3] = [
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/System/Library/Fonts/Supplemental/Arial.ttf",
    "/Library/Fonts/Arial.ttf",
];

const NAME_PX: u32 = 26;
const TEXT_PX: u32 = 30;
const LINE_H: i32 = 38;
const PANEL: [u8; 4] = [24, 16, 12, 178];
const NAME_INK: [u8; 4] = [255, 214, 150, 255];
const TEXT_INK: [u8; 4] = [255, 248, 238, 255];
const RADIUS: f64 = 18.0;

pub struct Captioner {
    font: Vec<u8>,
    id: usize,
}

/// One rendered glyph: its grey bitmap, where it sits from the pen, and the pen's move after it (26.6).
struct Glyph {
    left: i32,
    top: i32,
    w: usize,
    h: usize,
    px: Vec<u8>,
    advance: i64,
}

/// A FreeType face (which may not cross threads: one is made a thread, `Captioner::with_face`) and what it drew.
struct Ft {
    face: Face,
    _lib: Library,
    size: u32,
    glyphs: HashMap<(u32, u32), Rc<Glyph>>,
    kerns: HashMap<(u32, u32, u32), i64>,
}

thread_local! {
    static FT: RefCell<HashMap<usize, Ft>> = RefCell::new(HashMap::new());
}

static NEXT_ID: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl Ft {
    fn sized(&mut self, px: u32) -> Result<()> {
        if self.size != px {
            self.face.set_pixel_sizes(0, px)?;
            self.size = px;
        }
        Ok(())
    }

    fn glyph(&mut self, px: u32, gid: u32) -> Result<Rc<Glyph>> {
        if let Some(g) = self.glyphs.get(&(px, gid)) {
            return Ok(g.clone());
        }
        self.sized(px)?;
        self.face
            .load_glyph(gid, LoadFlag::DEFAULT | LoadFlag::NO_BITMAP)?;
        let slot = self.face.glyph();
        slot.render_glyph(RenderMode::Normal)?;
        let bm = slot.bitmap();
        let (w, h, pitch) = (bm.width() as usize, bm.rows() as usize, bm.pitch());
        let buf = bm.buffer();
        let mut out = vec![0u8; w * h];
        for y in 0..h {
            let row = if pitch >= 0 {
                y * pitch as usize
            } else {
                (h - 1 - y) * (-pitch) as usize
            };
            out[y * w..y * w + w].copy_from_slice(&buf[row..row + w]);
        }
        let g = Rc::new(Glyph {
            left: slot.bitmap_left(),
            top: slot.bitmap_top(),
            w,
            h,
            px: out,
            advance: (slot.linear_hori_advance() + 512) >> 10,
        });
        self.glyphs.insert((px, gid), g.clone());
        Ok(g)
    }

    fn kern(&mut self, px: u32, a: u32, b: u32) -> Result<i64> {
        if let Some(k) = self.kerns.get(&(px, a, b)) {
            return Ok(*k);
        }
        self.sized(px)?;
        let k = self.face.get_kerning(a, b, KerningMode::KerningUnfitted)?.x;
        self.kerns.insert((px, a, b), k);
        Ok(k)
    }
}

/// The first caption font that exists here (`DMA_FILM_FONT` first).
pub fn font_path() -> Option<PathBuf> {
    std::env::var_os("DMA_FILM_FONT")
        .map(PathBuf::from)
        .into_iter()
        .chain(FONTS.iter().map(PathBuf::from))
        .find(|p| p.exists())
}

#[inline]
fn mul_div255(a: i32, b: i32) -> i32 {
    let t = a * b + 128;
    ((t >> 8) + t) >> 8
}

impl Captioner {
    pub fn load(p: &Path) -> Result<Captioner> {
        let b = std::fs::read(p).with_context(|| format!("no caption font at {}", p.display()))?;
        let c = Captioner {
            font: b,
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
        };
        c.with_face(|_| Ok(()))?;
        Ok(c)
    }

    fn with_face<T>(&self, f: impl FnOnce(&mut Ft) -> Result<T>) -> Result<T> {
        FT.with(|m| {
            let mut m = m.borrow_mut();
            if let std::collections::hash_map::Entry::Vacant(e) = m.entry(self.id) {
                let lib = Library::init()?;
                let face = lib.new_memory_face(self.font.clone(), 0)?;
                e.insert(Ft {
                    face,
                    _lib: lib,
                    size: 0,
                    glyphs: HashMap::new(),
                    kerns: HashMap::new(),
                });
            }
            f(m.get_mut(&self.id).unwrap())
        })
    }

    /// Text at (`x`, `y`) (the top of its ascender, Pillow's default anchor) blended into the RGBA panel layer.
    fn text(
        &self,
        layer: &mut [u8],
        w: usize,
        h: usize,
        x: i32,
        y: i32,
        px: u32,
        s: &str,
        ink: [u8; 4],
    ) -> Result<()> {
        self.with_face(|ft| {
            ft.sized(px)?;
            let asc = ft
                .face
                .size_metrics()
                .ok_or_else(|| anyhow!("a font without sizes"))?
                .ascender;
            let base = y + ((asc + 32) >> 6) as i32;
            let mut pen: i64 = 0; // 26.6
            let mut prev: Option<u32> = None;
            for c in s.chars() {
                let gid = ft.face.get_char_index(c as usize).unwrap_or(0);
                if let Some(p) = prev {
                    pen += ft.kern(px, p, gid)?;
                }
                let g = ft.glyph(px, gid)?;
                let ox = x + ((pen + 32) >> 6) as i32 + g.left;
                let oy = base - g.top;
                for gy in 0..g.h {
                    for gx in 0..g.w {
                        let m = g.px[gy * g.w + gx] as i32;
                        if m == 0 {
                            continue;
                        }
                        let (xx, yy) = (ox + gx as i32, oy + gy as i32);
                        if xx < 0 || yy < 0 || xx as usize >= w || yy as usize >= h {
                            continue;
                        }
                        let i = (yy as usize * w + xx as usize) * 4;
                        for k in 0..4 {
                            let d = layer[i + k] as i32;
                            layer[i + k] =
                                (d + mul_div255(ink[k] as i32 - d, m)).clamp(0, 255) as u8;
                        }
                    }
                }
                pen += g.advance;
                prev = Some(gid);
            }
            Ok(())
        })
    }

    /// The panel with `name` and `lines` on the RGB picture `img` (`w` x `h`); returns the panel's box.
    pub fn draw(
        &self,
        img: &mut [u8],
        w: usize,
        h: usize,
        name: &str,
        lines: &[String],
    ) -> [usize; 4] {
        let box_h = 20 + 32 + LINE_H * lines.len() as i32 + 14;
        let (x0, x1, y1) = (140i32, w as i32 - 140, h as i32 - 28);
        let y0 = y1 - box_h;
        let (lw, lh) = ((x1 - x0 + 1) as usize, (y1 - y0 + 1) as usize);
        let mut layer = vec![0u8; lw * lh * 4];
        for ly in 0..lh {
            for lx in 0..lw {
                if inside_rounded(
                    lx as f64,
                    ly as f64,
                    (lw - 1) as f64,
                    (lh - 1) as f64,
                    RADIUS,
                ) {
                    layer[(ly * lw + lx) * 4..(ly * lw + lx) * 4 + 4].copy_from_slice(&PANEL);
                }
            }
        }
        // a glyph FreeType cannot draw leaves its place blank rather than failing the frame
        let _ = self.text(&mut layer, lw, lh, 26, 14, NAME_PX, name, NAME_INK);
        for (k, ln) in lines.iter().enumerate() {
            let y = 14 + 34 + k as i32 * LINE_H;
            let _ = self.text(&mut layer, lw, lh, 26, y, TEXT_PX, ln, TEXT_INK);
        }
        for ly in 0..lh {
            for lx in 0..lw {
                let (x, y) = (x0 as usize + lx, y0 as usize + ly);
                if x >= w || y >= h {
                    continue;
                }
                let i = (y * w + x) * 3;
                let mut c = [img[i], img[i + 1], img[i + 2]];
                crate::cv::over_opaque(&mut c, &layer[(ly * lw + lx) * 4..(ly * lw + lx) * 4 + 4]);
                img[i..i + 3].copy_from_slice(&c);
            }
        }
        [
            x0 as usize,
            y0 as usize,
            (x1 + 1) as usize,
            (y1 + 1) as usize,
        ]
    }
}

fn inside_rounded(x: f64, y: f64, w: f64, h: f64, r: f64) -> bool {
    let cx = if x < r {
        r
    } else if x > w - r {
        w - r
    } else {
        x
    };
    let cy = if y < r {
        r
    } else if y > h - r {
        h - r
    } else {
        y
    };
    let (dx, dy) = (x - cx, y - cy);
    dx * dx + dy * dy <= r * r
}

/// Python's `textwrap.wrap(text, width)` for caption text: words joined greedily, a word longer than a line
/// broken, a hyphenated word broken after its hyphens.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut chunks: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        // break after hyphens between letters, as textwrap's word splitter does
        let cs: Vec<char> = word.chars().collect();
        let mut cur = String::new();
        for (i, &c) in cs.iter().enumerate() {
            cur.push(c);
            if c == '-'
                && i > 0
                && i + 1 < cs.len()
                && cs[i - 1].is_alphanumeric()
                && cs[i + 1].is_alphanumeric()
            {
                chunks.push(std::mem::take(&mut cur));
            }
        }
        if !cur.is_empty() {
            chunks.push(cur);
        }
        chunks.push(" ".into());
    }
    chunks.pop();
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut i = 0;
    while i < chunks.len() {
        let c = &chunks[i];
        if c == " " && line.is_empty() {
            i += 1;
            continue;
        }
        let n = line.chars().count();
        let cn = c.chars().count();
        if n + cn <= width {
            line.push_str(c);
            i += 1;
        } else if line.is_empty() || line.trim().is_empty() {
            // a chunk longer than a line: as much of it as fits
            let head: String = c.chars().take(width - n).collect();
            let rest: String = c.chars().skip(width - n).collect();
            line.push_str(&head);
            chunks[i] = rest;
            lines.push(std::mem::take(&mut line).trim_end().to_string());
        } else {
            lines.push(std::mem::take(&mut line).trim_end().to_string());
        }
    }
    let last = line.trim_end().to_string();
    if !last.is_empty() {
        lines.push(last);
    }
    lines
}

/// `render.caption_pages`: the text wrapped at 58 and cut into pages of at most three lines.
pub fn pages(text: &str) -> Vec<Vec<String>> {
    let mut lines = wrap(text, 58);
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines.chunks(3).map(|c| c.to_vec()).collect()
}

/// `render.page_at`: the page showing at fraction `u` of the line, each held for its share of the words.
pub fn page_at(pages: &[Vec<String>], u: f64) -> Vec<String> {
    let words: Vec<usize> = pages
        .iter()
        .map(|p| {
            p.iter()
                .map(|l| l.split_whitespace().count())
                .sum::<usize>()
                .max(1)
        })
        .collect();
    let total: usize = words.iter().sum();
    let mut acc = 0;
    for (p, w) in pages.iter().zip(&words) {
        acc += w;
        if u * (total as f64) < acc as f64 {
            return p.clone();
        }
    }
    pages.last().cloned().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_like_textwrap() {
        let t = "Hi, you must be Bram. I'm Ada, Maya's agent... and I have to say, snow falling past a castle window is a very unfair advantage for a first date.";
        let w = wrap(t, 58);
        assert_eq!(
            w[0],
            "Hi, you must be Bram. I'm Ada, Maya's agent... and I have"
        );
        assert!(w.iter().all(|l| l.chars().count() <= 58));
        assert_eq!(
            wrap("a well-known fact", 7),
            vec!["a well-", "known", "fact"]
        );
        assert_eq!(wrap("", 58), Vec::<String>::new());
    }

    #[test]
    fn pages_hold_their_share_of_words() {
        let p = vec![vec!["a b c".to_string()], vec!["d".to_string()]];
        assert_eq!(page_at(&p, 0.0), p[0]);
        assert_eq!(page_at(&p, 0.8), p[1]);
    }
}
