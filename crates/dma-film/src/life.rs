//! Implements 5:4:21k, 13:14:1c: how a seated character moves when nothing in the script moves it, ported from
//! `dma_studio.date.life` value for value (checked against that module's own numbers, 13:14:8d): breathing with its
//! own rate and a wandering phase, weight shifts every several seconds, layered noise, a dip of the head on stressed
//! syllables while speaking, a listener's nods, and less of all of it while listening. Every curve is a function of
//! time alone.

use crate::rng::Rng;

pub const REACH: f64 = 60.0;
pub const CHEST: f64 = 220.0;
pub const BREATH_HZ: [f64; 2] = [0.215, 0.262];
pub const BREATH_LIFT: f64 = 0.0033;
pub const INHALE: f64 = 0.4;
pub const SWAY_DEG: f64 = 0.22;
pub const HEAD_SWAY_DEG: f64 = 0.4;
pub const SHIFT_EVERY: (f64, f64) = (5.0, 11.0);
pub const SHIFT_TAKES: (f64, f64) = (0.9, 1.5);
pub const SHIFT_DEG: f64 = 0.55;
pub const SHIFT_HEAD_DEG: f64 = 1.2;
pub const EMPH_GAP: f64 = 0.8;
pub const EMPH_UP: f64 = 0.16;
pub const EMPH_DOWN: f64 = 0.38;
pub const EMPH_LEAD: f64 = 0.1;
pub const EMPH_DROP: f64 = 1.4;
pub const EMPH_TIP: f64 = 1.1;
pub const EMPH_LEAN: f64 = 0.3;
pub const EMPH_LIFT: f64 = -0.0022;
pub const NOD_UP: f64 = 0.22;
pub const NOD_DOWN: f64 = 0.42;
pub const NOD_GAP: f64 = 2.5;
pub const NOD_DROP: f64 = 3.2;
pub const NOD_TIP: f64 = 2.0;
pub const SETTLE_LIFT: f64 = -0.008;
pub const SETTLE_TAU: f64 = 0.09;
pub const LISTEN: f64 = 0.5;

pub fn ease(u: f64) -> f64 {
    let u = u.clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

/// 0 to 1 over `up` seconds and back over `down`, eased both ways.
pub fn bump(u: f64, up: f64, down: f64) -> f64 {
    if u <= 0.0 || u >= up + down {
        return 0.0;
    }
    if u < up {
        ease(u / up)
    } else {
        1.0 - ease((u - up) / down)
    }
}

fn slope(seed: i64, i: i64) -> f64 {
    let mut x = (i
        .wrapping_mul(0x9E37_79B1)
        .wrapping_add(seed.wrapping_mul(0x85EB_CA77))
        .wrapping_add(0x1656_67B1)) as u32;
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    x = x.wrapping_mul(0x297A_2D39);
    x ^= x >> 15;
    x as f64 / 0x7FFF_FFFF as f64 - 1.0
}

/// Gradient noise in about -1..1: zero at whole numbers with a random slope there, twice differentiable.
pub fn noise(x: f64, seed: i64) -> f64 {
    let i = x.floor();
    let f = x - i;
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let i = i as i64;
    2.0 * ((1.0 - u) * slope(seed, i) * f + u * slope(seed, i + 1) * (f - 1.0))
}

/// Three octaves of noise, the slowest the largest.
pub fn drift(t: f64, seed: i64, hz: f64) -> f64 {
    0.62 * noise(t * hz, seed)
        + 0.28 * noise(t * hz * 2.17 + 31.4, seed + 1)
        + 0.10 * noise(t * hz * 4.6 + 7.7, seed + 2)
}

pub fn reach(h: f64) -> f64 {
    if h > 0.0 {
        h - REACH * (h / REACH).tanh()
    } else {
        0.0
    }
}

pub fn chest(h: f64) -> f64 {
    CHEST * (reach(h) / CHEST).tanh()
}

/// One character's own rhythm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Life {
    pub seed: i64,
    pub hz: f64,
    pub phase: f64,
}

pub fn plan(slot: usize, rng: &mut Rng) -> Life {
    let seed = rng.below(1 << 30) as i64;
    let hz = BREATH_HZ[slot % 2] * rng.uniform(0.96, 1.04);
    Life {
        seed,
        hz,
        phase: rng.random(),
    }
}

/// Weight shifts as (time, (torso lean, head tilt)) keys up to `until`, each new rest eased into and then held.
/// The keys before any time are the same whatever `until` is (13:14:4a).
pub fn shifts(until: f64, rng: &mut Rng) -> Vec<(f64, [f64; 2])> {
    let mut keys = vec![(0.0, [0.0, 0.0])];
    let mut t = rng.uniform(1.5, 6.0);
    while t < until {
        let prev = keys.last().unwrap().1;
        let mut lean = rng.uniform(-SHIFT_DEG, SHIFT_DEG);
        if (lean - prev[0]).abs() < 0.3 {
            lean = prev[0] - 0.45f64.copysign(if prev[0] == 0.0 { 1.0 } else { prev[0] });
        }
        let new = [lean, rng.uniform(-SHIFT_HEAD_DEG, SHIFT_HEAD_DEG)];
        let takes = rng.uniform(SHIFT_TAKES.0, SHIFT_TAKES.1);
        keys.push((t, prev));
        keys.push((t + takes, new));
        t += rng.uniform(SHIFT_EVERY.0, SHIFT_EVERY.1);
    }
    keys
}

/// The stressed syllables of one line that move the head: the first, then each at least `EMPH_GAP` later.
pub fn emphases(stresses: &[f64], rng: &mut Rng) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    for &s in stresses {
        if out.last().is_none_or(|l| s - l.0 >= EMPH_GAP) {
            out.push((s, rng.uniform(0.55, 1.0)));
        }
    }
    out
}

/// Nods at least `gap` apart, the earlier kept; a nod's fate depends only on the nods before it.
pub fn thin(times: &[f64], gap: f64) -> Vec<f64> {
    let mut s = times.to_vec();
    s.sort_by(f64::total_cmp);
    let mut out: Vec<f64> = Vec::new();
    for t in s {
        if out.last().is_none_or(|l| t - l >= gap) {
            out.push(t);
        }
    }
    out
}

pub fn breath(t: f64, life: &Life) -> f64 {
    let u = (life.hz * t + life.phase + 0.5 * drift(t, life.seed + 10, 0.05)).rem_euclid(1.0);
    let wave = if u < INHALE {
        -(std::f64::consts::PI * u / INHALE).cos()
    } else {
        (std::f64::consts::PI * (u - INHALE) / (1.0 - INHALE)).cos()
    };
    wave * (1.0 + 0.25 * drift(t, life.seed + 20, 0.04))
}

pub fn emphasis(t: f64, emph: &[(f64, f64)]) -> f64 {
    emph.iter()
        .map(|&(s, w)| w * bump(t - s + EMPH_LEAD, EMPH_UP, EMPH_DOWN))
        .fold(0.0, f64::max)
}

pub fn nod(t: f64, times: &[f64]) -> f64 {
    times
        .iter()
        .map(|&s| bump(t - s, NOD_UP, NOD_DOWN))
        .fold(0.0, f64::max)
}

pub fn settle(since: f64) -> f64 {
    if since <= 0.0 || since > 1.0 {
        return 0.0;
    }
    let u = since / SETTLE_TAU;
    u * (1.0 - u).exp()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    pub lean: f64,
    pub lift: f64,
    pub head_tilt: f64,
    pub head_drop: f64,
}

/// `talk` 1 while speaking and 0 while listening; `lean` the line's lean-in, `shift` the weight shift's (lean, head
/// tilt), `tilt` the line's own head tilt, `since` the seconds since a pose change.
pub fn motion(
    t: f64,
    life: &Life,
    talk: f64,
    lean: f64,
    shift: [f64; 2],
    tilt: f64,
    emph: &[(f64, f64)],
    nods: &[f64],
    since: f64,
) -> Motion {
    let live = LISTEN + (1.0 - LISTEN) * talk;
    let (e, n) = (emphasis(t, emph), nod(t, nods));
    Motion {
        lean: lean + shift[0] + SWAY_DEG * live * drift(t, life.seed + 30, 0.12) + EMPH_LEAN * e,
        lift: BREATH_LIFT * breath(t, life) + EMPH_LIFT * e + SETTLE_LIFT * settle(since),
        head_tilt: tilt
            + shift[1]
            + HEAD_SWAY_DEG * live * drift(t, life.seed + 40, 0.1)
            + EMPH_TIP * e
            + NOD_TIP * n,
        head_drop: EMPH_DROP * e + NOD_DROP * n,
    }
}
