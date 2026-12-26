//! Implements 13:14:4a: the timeline's small generators. Each choice draws from its own SplitMix64, seeded by the
//! first eight bytes (little-endian) of SHA-256 of a key naming the date's seed and what it is for, so a line's
//! choices never depend on how many numbers an earlier line drew, and any later port agrees.

use sha2::{Digest, Sha256};

#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    /// The generator for `key`, e.g. `"7:ada:life"` or `"7:line3:tilt"`.
    pub fn keyed(key: &str) -> Rng {
        let d = Sha256::digest(key.as_bytes());
        Rng(u64::from_le_bytes(d[..8].try_into().unwrap()))
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in [0, 1), 53 bits.
    pub fn random(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0)
    }

    pub fn uniform(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.random()
    }

    /// Uniform in 0..n.
    pub fn below(&mut self, n: u64) -> u64 {
        ((self.random() * n as f64) as u64).min(n.saturating_sub(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyed_generators_are_fixed_and_independent() {
        let mut a = Rng::keyed("7:ada:life");
        let mut b = Rng::keyed("7:ada:life");
        let mut c = Rng::keyed("7:bram:life");
        let (x, y, z) = (a.random(), b.random(), c.random());
        assert_eq!(x, y);
        assert_ne!(x, z);
        assert!((0.0..1.0).contains(&x));
        // SHA-256("k") starts 8254c329a92850f6: the seed is those bytes read little-endian
        assert_eq!(
            Rng::keyed("k").0,
            u64::from_le_bytes([0x82, 0x54, 0xc3, 0x29, 0xa9, 0x28, 0x50, 0xf6])
        );
        let n: Vec<u64> = (0..1000).map(|_| a.below(2)).collect();
        assert!(n.iter().all(|&v| v < 2) && n.contains(&0) && n.contains(&1));
    }
}
