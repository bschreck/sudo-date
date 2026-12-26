//! Implements 13:14:10o, 13:14:10q: the character kit in Rust (milestone 11). `measure` measures a kit's drawings
//! as `dma_studio.kit.measure` does, on `morph` (scipy's binary morphology), `contour` (OpenCV's outlines) and
//! `phase` (reading and aligning the drawings); `pack` writes `kit.zip` as `dma_studio.kit.build.pack`.

pub mod bake;
pub mod contour;
pub mod measure;
pub mod morph;
pub mod phase;
pub mod pil;
pub mod work;

use anyhow::{Context, Result};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for i in 0..256u32 {
        let mut c = i;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        table[i as usize] = c;
    }
    let mut c = !0u32;
    for &b in data {
        c = table[((c ^ b as u32) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

/// A zip of `files` (name, bytes), each stored.
pub fn zip_stored(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        let off = out.len() as u32;
        let crc = crc32(data);
        let n = name.as_bytes();
        let local = |v: &mut Vec<u8>, sig: u32| {
            v.extend_from_slice(&sig.to_le_bytes());
        };
        local(&mut out, 0x0403_4b50);
        out.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0x21, 0]); // version, flags, stored, time, date (1980-01-01)
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(n.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(n);
        out.extend_from_slice(data);
        local(&mut central, 0x0201_4b50);
        central.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0x21, 0]);
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(n.len() as u16).to_le_bytes());
        central.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]); // extra, comment, disk, attrs
        central.extend_from_slice(&off.to_le_bytes());
        central.extend_from_slice(n);
    }
    let cd_off = out.len() as u32;
    let cd_len = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_len.to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    out
}

/// `pack(out)`: `out/kit.zip` holding `kit.json` and the drawings its poses name.
pub fn pack(dir: &Path) -> Result<PathBuf> {
    let kj = std::fs::read(dir.join("kit.json")).context("reading kit.json")?;
    let kit: serde_json::Value = serde_json::from_slice(&kj)?;
    let names: BTreeSet<String> = kit["poses"]
        .as_object()
        .map(|o| {
            o.values()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let mut files = vec![("kit.json".to_string(), kj)];
    for n in names {
        let f = format!("{n}.png");
        files.push((
            f.clone(),
            std::fs::read(dir.join(&f)).with_context(|| format!("reading {f}"))?,
        ));
    }
    let z = dir.join("kit.zip");
    std::fs::write(&z, zip_stored(&files))?;
    Ok(z)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u16_at(z: &[u8], i: usize) -> usize {
        u16::from_le_bytes([z[i], z[i + 1]]) as usize
    }

    fn u32_at(z: &[u8], i: usize) -> usize {
        u32::from_le_bytes([z[i], z[i + 1], z[i + 2], z[i + 3]]) as usize
    }

    #[test]
    fn the_zip_directory_names_each_file_at_its_offset() {
        let files = vec![
            ("kit.json".to_string(), b"{}".to_vec()),
            ("rest.png".to_string(), vec![7u8; 300]),
        ];
        let z = zip_stored(&files);
        let e = z.len() - 22;
        assert_eq!(u32_at(&z, e), 0x0605_4b50);
        assert_eq!(u16_at(&z, e + 10), 2);
        let mut c = u32_at(&z, e + 16);
        for (name, data) in &files {
            assert_eq!(u32_at(&z, c), 0x0201_4b50);
            assert_eq!(u32_at(&z, c + 16), crc32(data) as usize);
            let n = u16_at(&z, c + 28);
            assert_eq!(&z[c + 46..c + 46 + n], name.as_bytes());
            let off = u32_at(&z, c + 42);
            assert_eq!(u32_at(&z, off), 0x0403_4b50);
            assert_eq!(&z[off + 30..off + 30 + n], name.as_bytes());
            assert_eq!(&z[off + 30 + n..off + 30 + n + data.len()], &data[..]);
            c += 46 + n;
        }
        assert_eq!(c, e);
    }

    #[test]
    fn crc_of_a_known_string() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }
}
