//! Shared by the integration tests: scratch folders and the made-up art of `dma_film::fixture` (13:14:8d).
#![allow(dead_code)]

use dma_film::fixture;
use std::path::{Path, PathBuf};

/// A scratch folder removed when dropped (the made-up scene alone is about 85 MB of raw cells).
pub struct Tmp(PathBuf);

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl std::ops::Deref for Tmp {
    type Target = PathBuf;
    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

pub fn tmp(name: &str) -> Tmp {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("dma-film-test-{}-{name}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Tmp(d)
}

/// `dir` as a `.tar.zst`, the way `dma_studio.film.bake --pack` writes it.
pub fn pack(dir: &Path, out: &Path) {
    let f = std::fs::File::create(out).unwrap();
    let enc = zstd::Encoder::new(f, 3).unwrap();
    let mut b = tar::Builder::new(enc);
    b.append_dir_all(".", dir).unwrap();
    b.into_inner().unwrap().finish().unwrap();
}

/// A made-up scene pack and the two seats' atlases: (the folder holding them, scene, left, right).
pub fn art() -> (Tmp, PathBuf, PathBuf, PathBuf) {
    let d = tmp("art");
    fixture::scene(&d.join("scene")).unwrap();
    fixture::character(&d.join("left"), 0).unwrap();
    fixture::character(&d.join("right"), 1).unwrap();
    let (s, l, r) = (d.join("scene"), d.join("left"), d.join("right"));
    (d, s, l, r)
}
