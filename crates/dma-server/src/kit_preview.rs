// Implements 13:3:1i, 13:3:1k, 13:3:1o — an own character's preview, made from its kit the way the cast's are (13:3:2e): the base
// drawing with its green table band drawn as the café table, 512 px tall.
use std::io::Read;

/// The café's drawn table top (5:4:20d), as `kits.TABLE_RGB`.
pub const TABLE_RGB: [u8; 3] = [209, 146, 103];
const INK: [u8; 3] = [46, 33, 27];
/// The preview's height, as the cast's.
pub const HEIGHT: u32 = 512;
/// The most a kit's file may inflate to; a kit's drawings are a few MB.
const MAX_FILE: u64 = 48 * 1024 * 1024;

/// One file of a zip, by name: stored or deflated, read through the central directory (kit zips are written by
/// Python's `zipfile`, 13:3:1d). `None` when the zip is malformed or has no such file.
pub fn zip_file(zip: &[u8], name: &str) -> Option<Vec<u8>> {
    let u16_at = |o: usize| zip.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let u32_at = |o: usize| zip.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    // The end of central directory record, searched back over its comment.
    let eocd = (0..=zip.len().checked_sub(22)?).rev().take(65_557).find(|&o| zip[o..].starts_with(b"PK\x05\x06"))?;
    let entries = u16_at(eocd + 10)?;
    let mut o = u32_at(eocd + 16)?;
    for _ in 0..entries {
        if !zip.get(o..)?.starts_with(b"PK\x01\x02") {
            return None;
        }
        let method = u16_at(o + 10)?;
        let size = u32_at(o + 20)?;
        let (n, extra, comment) = (u16_at(o + 28)?, u16_at(o + 30)?, u16_at(o + 32)?);
        let local = u32_at(o + 42)?;
        let entry = zip.get(o + 46..o + 46 + n)?;
        o += 46 + n + extra + comment;
        if entry != name.as_bytes() {
            continue;
        }
        if !zip.get(local..)?.starts_with(b"PK\x03\x04") {
            return None;
        }
        let start = local + 30 + u16_at(local + 26)? + u16_at(local + 28)?;
        let data = zip.get(start..start.checked_add(size)?)?;
        let mut out = Vec::new();
        match method {
            0 => out.extend_from_slice(data),
            8 => {
                flate2::read::DeflateDecoder::new(data).take(MAX_FILE).read_to_end(&mut out).ok()?;
            }
            _ => return None,
        }
        return Some(out);
    }
    None
}

/// The base drawing's file in a kit: `kit.json`'s `poses.rest`, else `rest`.
fn rest_name(zip: &[u8]) -> String {
    zip_file(zip, "kit.json")
        .and_then(|j| serde_json::from_slice::<serde_json::Value>(&j).ok())
        .and_then(|v| v["poses"]["rest"].as_str().map(str::to_owned))
        .filter(|n| !n.is_empty() && !n.contains('/') && !n.contains(".."))
        .unwrap_or_else(|| "rest".into())
}

/// The table band's screen green as the kit's edits paint it (about #03FA04), and nothing a character is coloured
/// with: a green character's body (about #5AA050 for an uploaded kaiju, 13:3:1k) is far from it in every channel.
fn screen_green(p: [u8; 3]) -> bool {
    let [r, g, b] = p.map(i32::from);
    g >= 190 && r <= 110 && b <= 110 && g - r.max(b) >= 120
}

/// A greenish pixel, which is keyed only on the band's own anti-aliased edge (13:3:1k).
fn greenish(p: [u8; 3]) -> bool {
    let [r, g, b] = p.map(i32::from);
    (g > r * 16 / 10 && g > 120 && b < 90) || (g > 200 && r < 60 && b < 60)
}

/// The band's soft shadow under hands and mug (about #23A528): a darker green of the same pure hue, still far from a
/// character's flat greens (13:3:1k).
fn band_shade(p: [u8; 3]) -> bool {
    let [r, g, b] = p.map(i32::from);
    g >= 120 && r <= 70 && b <= 70 && g - r.max(b) >= 90
}

/// The pixels to draw as the table (13:3:1k): the band's screen green; its shade, where it lies on the band (from the
/// band's top row down, joined to the screen green); and greenish pixels within `FRINGE` px of those, the band's
/// anti-aliased edge. A character's own greens elsewhere stay as drawn.
const FRINGE: i64 = 2;
fn screen_mask(img: &image::RgbImage) -> Vec<bool> {
    let (w, h) = (img.width() as i64, img.height() as i64);
    let at = |x: i64, y: i64| img.get_pixel(x as u32, y as u32).0;
    let mut mask: Vec<bool> = img.pixels().map(|p| screen_green(p.0)).collect();
    // The band's top: the first row more than 5% screen green.
    let Some(y0) = (0..h).find(|&y| (0..w).filter(|&x| mask[(y * w + x) as usize]).count() * 20 > w as usize) else {
        // 13:3:1o: no screen green at all, as when the edit painted the band in a muted green
        add_band_level_greens(img, &mut mask);
        return mask;
    };
    let mut todo: Vec<(i64, i64)> = (0..w * h).filter(|&i| mask[i as usize]).map(|i| (i % w, i / w)).collect();
    while let Some((x, y)) = todo.pop() {
        for (xx, yy) in [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)] {
            if xx >= 0 && yy >= y0 && xx < w && yy < h {
                let i = (yy * w + xx) as usize;
                if !mask[i] && band_shade(at(xx, yy)) {
                    mask[i] = true;
                    todo.push((xx, yy));
                }
            }
        }
    }
    add_band_level_greens(img, &mut mask);
    let core = mask.clone();
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as usize;
            if core[i] || !greenish(at(x, y)) {
                continue;
            }
            mask[i] = (-FRINGE..=FRINGE).any(|dy| {
                (-FRINGE..=FRINGE).any(|dx| {
                    let (xx, yy) = (x + dx, y + dy);
                    xx >= 0 && yy >= 0 && xx < w && yy < h && core[(yy * w + xx) as usize]
                })
            });
        }
    }
    mask
}

/// The film bake's band green (`dma_film::kit::measure::alpha`), which also takes a band the edit painted in a muted
/// green (@dj_lowpass, about #71A474) and a table's darker front face below an ink lip (@deadlift_daemon, about
/// #19A03D): 13:3:1o.
fn film_green(p: [u8; 3]) -> bool {
    let [r, g, b] = p.map(i32::from);
    (g > 150 && r < 120 && b < 120) || (g > 90 && r < 70 && b < 70 && g * 10 > r * 18)
}

/// 13:3:1o: adds to `mask` the film-green regions the bake draws as the table: as `measure::alpha`, every region of
/// more than 30 px whose top row is no more than 10 px above the band's top: the first row more than 5% screen green,
/// or, with none (a band painted all in a muted green), the highest top of the regions on the bottom row. A
/// character's own greens start well above the band and stay as drawn, even where they touch it; with neither, nothing
/// is added.
fn add_band_level_greens(img: &image::RgbImage, mask: &mut [bool]) {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let green: Vec<bool> = img.pixels().map(|p| film_green(p.0)).collect();
    let mut label = vec![0u32; w * h];
    // (size, top row, on the bottom row) per region, from 1
    let mut regions: Vec<(usize, usize, bool)> = vec![(0, 0, false)];
    for start in 0..w * h {
        if !green[start] || label[start] != 0 {
            continue;
        }
        let id = regions.len() as u32;
        let mut r = (0usize, usize::MAX, false);
        label[start] = id;
        let mut todo = vec![start];
        while let Some(i) = todo.pop() {
            let (x, y) = (i % w, i / w);
            r.0 += 1;
            r.1 = r.1.min(y);
            r.2 |= y == h - 1;
            let mut push = |j: usize| {
                if green[j] && label[j] == 0 {
                    label[j] = id;
                    todo.push(j);
                }
            };
            if x > 0 {
                push(i - 1);
            }
            if x + 1 < w {
                push(i + 1);
            }
            if y > 0 {
                push(i - w);
            }
            if y + 1 < h {
                push(i + w);
            }
        }
        regions.push(r);
    }
    let base_top = regions.iter().skip(1).filter(|r| r.2).map(|r| r.1).min();
    let screen_top = (0..h).find(|&y| (0..w).filter(|&x| mask[y * w + x]).count() * 20 > w);
    let Some(top) = screen_top.or(base_top) else {
        return;
    };
    let keep: Vec<bool> = regions.iter().enumerate().map(|(i, r)| i > 0 && r.0 > 30 && r.1 + 10 >= top).collect();
    for (m, &l) in mask.iter_mut().zip(&label) {
        if l != 0 && keep[l as usize] {
            *m = true;
        }
    }
}

/// The kit's seated base drawing, as stored in its zip (13:3:1l).
pub fn rest_drawing(zip: &[u8]) -> Option<Vec<u8>> {
    zip_file(zip, &format!("{}.png", rest_name(zip)))
}

/// The preview PNG of a kit zip (13:3:1i), or `None` when the kit has no readable base drawing.
pub fn from_kit(zip: &[u8]) -> Option<Vec<u8>> {
    let rest = zip_file(zip, &format!("{}.png", rest_name(zip)))?;
    let mut img = image::load_from_memory_with_format(&rest, image::ImageFormat::Png).ok()?.to_rgb8();
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    // The band's top: the first row more than 5% green, as `kits.preview` finds it.
    let key = screen_mask(&img);
    let keyed = |x: u32, y: u32| key[(y * w + x) as usize];
    let green_rows: Vec<bool> = (0..h).map(|y| (0..w).filter(|&x| keyed(x, y)).count() * 20 > w as usize).collect();
    if let Some(y0) = green_rows.iter().position(|&g| g).map(|y| y as u32) {
        let k = (h / 600).max(1);
        let lip = y0 + (h - y0) * 66 / 100;
        let lw = 3 * k;
        let from = y0.saturating_sub(20 * k);
        let mut top_edge = vec![None::<u32>; w as usize];
        for y in from..h {
            for x in 0..w {
                let on_screen = keyed(x, y);
                let p = img.get_pixel_mut(x, y);
                if on_screen {
                    p.0 = if y < lip { TABLE_RGB } else { TABLE_RGB.map(|c| (u32::from(c) * 8 / 10) as u8) };
                    top_edge[x as usize].get_or_insert(y);
                }
            }
        }
        // The top's back edge, where background shows above it, and the lip's edge, in ink.
        for (x, top) in top_edge.iter().enumerate() {
            let x = x as u32;
            if let Some(t) = *top
                && t <= y0 + 4 * k
            {
                for y in t..(t + lw).min(h) {
                    img.get_pixel_mut(x, y).0 = INK;
                }
            }
            if top.is_some() && lip < h {
                for y in lip..(lip + lw).min(h) {
                    let p = img.get_pixel_mut(x, y);
                    if p.0 == TABLE_RGB || p.0 == TABLE_RGB.map(|c| (u32::from(c) * 8 / 10) as u8) {
                        p.0 = INK;
                    }
                }
            }
        }
    }
    let out_w = ((u64::from(w) * u64::from(HEIGHT) + u64::from(h) / 2) / u64::from(h)).max(1) as u32;
    let small = image::imageops::resize(&img, out_w, HEIGHT, image::imageops::FilterType::Lanczos3);
    let mut png = Vec::new();
    image::DynamicImage::ImageRgb8(small)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .ok()?;
    Some(png)
}

/// Kit zips for tests (13:3:1i), here so the server's integration tests can make one too.
#[doc(hidden)]
pub mod testing {
    use std::io::Write;

    /// A kit zip as Python's `zipfile` writes it, deflated, with a `rest.png` of cream background, a dark figure and
    /// a green band across its bottom third.
    pub fn test_kit(w: u32, h: u32) -> Vec<u8> {
        let mut img = image::RgbImage::from_pixel(w, h, image::Rgb([251, 243, 230]));
        for y in 0..h {
            for x in 0..w {
                if y >= h * 2 / 3 {
                    img.put_pixel(x, y, image::Rgb([20, 230, 30]));
                } else if (x as i32 - w as i32 / 2).abs() < (w / 6) as i32 && y > h / 4 {
                    img.put_pixel(x, y, image::Rgb([90, 60, 160]));
                }
            }
        }
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        zip_of(&[("kit.json", br#"{"poses":{"rest":"rest"}}"#.to_vec()), ("rest.png", png)])
    }

    /// A deflated zip of `files`, with a central directory.
    pub fn zip_of(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in files {
            let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            e.write_all(data).unwrap();
            let comp = e.finish().unwrap();
            let crc = {
                let mut c = flate2::Crc::new();
                c.update(data);
                c.sum()
            };
            let offset = out.len() as u32;
            let head = |sig: &[u8], central: bool| {
                let mut v = sig.to_vec();
                if central {
                    v.extend(20u16.to_le_bytes());
                }
                v.extend(20u16.to_le_bytes());
                v.extend(0u16.to_le_bytes());
                v.extend(8u16.to_le_bytes());
                v.extend([0u8; 4]);
                v.extend(crc.to_le_bytes());
                v.extend((comp.len() as u32).to_le_bytes());
                v.extend((data.len() as u32).to_le_bytes());
                v.extend((name.len() as u16).to_le_bytes());
                v.extend(0u16.to_le_bytes());
                if central {
                    // comment length, disk, internal and external attributes
                    v.extend([0u8; 10]);
                    v.extend(offset.to_le_bytes());
                }
                v.extend(name.as_bytes());
                v
            };
            out.extend(head(b"PK\x03\x04", false));
            out.extend(&comp);
            central.extend(head(b"PK\x01\x02", true));
        }
        let cd = out.len() as u32;
        out.extend(&central);
        out.extend(b"PK\x05\x06");
        out.extend([0u8; 4]);
        out.extend((files.len() as u16).to_le_bytes());
        out.extend((files.len() as u16).to_le_bytes());
        out.extend((central.len() as u32).to_le_bytes());
        out.extend(cd.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    #[test]
    fn a_kit_becomes_a_512_px_preview_with_the_band_drawn_as_the_table() {
        let png = from_kit(&test_kit(300, 400)).expect("a preview");
        let img = image::load_from_memory(&png).unwrap().to_rgb8();
        assert_eq!(img.dimensions(), (384, 512));
        let green = img.pixels().filter(|p| screen_green(p.0)).count();
        assert!(green < 50, "{green} keying-green pixels left");
        // The table top and its darker lip.
        assert_eq!(img.get_pixel(20, 512 * 2 / 3 + 40).0, TABLE_RGB);
        let lip = img.get_pixel(20, 505).0;
        assert!(lip[0] < TABLE_RGB[0] && lip[0] > 120, "{lip:?}");
        // The figure is kept.
        let f = img.get_pixel(192, 250).0;
        assert!(f[2] > 140 && f[0] < 120, "{f:?}");
    }

    /// 13:3:1k (2026-12-16, an uploaded kaiju came out mottled brown): a green character keeps its greens, down to
    /// the band; only the band's screen green and its edge become the table.
    #[test]
    fn a_green_character_keeps_its_greens() {
        let (w, h) = (300u32, 400u32);
        let body = [[90u8, 160, 80], [90, 170, 80], [80, 130, 70], [70, 120, 60]];
        let mut img = image::RgbImage::from_pixel(w, h, image::Rgb([246, 246, 240]));
        for y in 0..h {
            for x in 0..w {
                if y >= h * 2 / 3 && (x as i32 - w as i32 / 2).abs() < (w / 3) as i32 && y < h * 2 / 3 + 12 {
                    // the band's soft shadow under the figure
                    img.put_pixel(x, y, image::Rgb([35, 165, 40]));
                } else if y >= h * 2 / 3 {
                    img.put_pixel(x, y, image::Rgb([3, 250, 4]));
                } else if (x as i32 - w as i32 / 2).abs() < (w / 4) as i32 && y > h / 4 {
                    // a kaiju's mottled flat greens, right down to the band
                    img.put_pixel(x, y, image::Rgb(body[((x / 3 + y / 5) % 4) as usize]));
                }
            }
        }
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let zip = zip_of(&[("kit.json", br#"{"poses":{"rest":"rest"}}"#.to_vec()), ("rest.png", png)]);
        let out = image::load_from_memory(&from_kit(&zip).expect("a preview")).unwrap().to_rgb8();
        let (ow, oh) = out.dimensions();
        // the body, down to just above the band, is still green, never the table's brown
        for y in [oh / 3, oh / 2, oh * 2 / 3 - 6] {
            for x in [ow / 2 - 20, ow / 2, ow / 2 + 20] {
                let [r, g, b] = out.get_pixel(x, y).0;
                assert!(g > r + 30 && g > b + 30, "body pixel at {x},{y} became {:?}", [r, g, b]);
            }
        }
        // and the band, its shadow too, is the table
        assert_eq!(out.get_pixel(10, oh * 2 / 3 + 40).0, TABLE_RGB);
        let shade = out.get_pixel(ow / 2, oh * 2 / 3 + 8).0;
        assert!(shade[0] > shade[1], "the band's shadow stayed green: {shade:?}");
    }

    fn preview_of(img: image::RgbImage) -> image::RgbImage {
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let zip = zip_of(&[("kit.json", br#"{"poses":{"rest":"rest"}}"#.to_vec()), ("rest.png", png)]);
        image::load_from_memory(&from_kit(&zip).expect("a preview")).unwrap().to_rgb8()
    }

    /// 13:3:1o (2026-12-20, @dj_lowpass): a band the edit painted in a muted green, as the film bakes it, is the
    /// table, not green.
    #[test]
    fn a_muted_green_band_is_the_table() {
        let (w, h) = (300u32, 400u32);
        let mut img = image::RgbImage::from_pixel(w, h, image::Rgb([249, 249, 239]));
        for y in 0..h {
            for x in 0..w {
                if y >= h * 3 / 4 {
                    img.put_pixel(x, y, image::Rgb([113, 164, 116]));
                } else if (x as i32 - w as i32 / 2).abs() < (w / 5) as i32 && y > h / 4 {
                    img.put_pixel(x, y, image::Rgb([140, 206, 236]));
                }
            }
        }
        let out = preview_of(img);
        let (ow, oh) = out.dimensions();
        let p = out.get_pixel(10, oh * 3 / 4 + 20).0;
        assert!(p[0] > p[1] && p[0] > p[2], "the band stayed green: {p:?}");
        assert_eq!(out.get_pixel(ow / 2, oh / 2).0, [140, 206, 236], "the character is as drawn");
    }

    /// 13:3:1o (2026-12-20, @deadlift_daemon): a table's darker green front face below an ink lip is the table too.
    #[test]
    fn a_tables_green_front_face_below_an_ink_lip_is_the_table() {
        let (w, h) = (300u32, 400u32);
        let mut img = image::RgbImage::from_pixel(w, h, image::Rgb([238, 235, 226]));
        for y in 0..h {
            for x in 0..w {
                let c = match y {
                    280..=319 => [3, 248, 2],
                    320..=323 => [52, 54, 59],
                    324..=343 => [25, 160, 61],
                    344..=347 => [52, 54, 59],
                    _ if y < 280 && (x as i32 - 150).abs() < 60 && y > 100 => [241, 129, 56],
                    _ => continue,
                };
                img.put_pixel(x, y, image::Rgb(c));
            }
        }
        let out = preview_of(img);
        let (_, oh) = out.dimensions();
        let face = out.get_pixel(10, (334 * oh) / h).0;
        assert!(face[0] > face[1], "the front face stayed green: {face:?}");
        let below = out.get_pixel(10, (380 * oh) / h).0;
        assert!(below[0] > 200 && below[1] > 200, "the backdrop below is untouched: {below:?}");
    }

    #[test]
    fn a_zip_without_a_base_drawing_has_no_preview() {
        assert!(from_kit(&zip_of(&[("kit.json", b"{}".to_vec())])).is_none());
        assert!(from_kit(b"PK\x03\x04 not really a zip").is_none());
        assert!(from_kit(&[]).is_none());
        // A rest name that leaves the zip is not followed.
        assert!(from_kit(&zip_of(&[("kit.json", br#"{"poses":{"rest":"../x"}}"#.to_vec())])).is_none());
    }
}
