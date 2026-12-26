//! Implements 13:14:4, 13:14:4a, 13:14:4b, 13:14:4c, 13:14:4e, 5:4:21d, 5:4:21j, 5:4:21k, 13:4:2a: the date's
//! performance, worked out a line at a time. `Plan::push` adds a line; every frame before `Plan::horizon` is then
//! final, whatever lines come later. The rules are `render.build`'s (starts on a frame, the voices' own pause
//! inside a stretch, lean-ins, head tilts, glances away, gestures, sips, nods, laughs, blinks, weight shifts,
//! breathing), re-cut so a line touches nothing before the previous horizon (13:14:4e), and `Plan::state` turns
//! the timeline at a moment into the `FrameState` that `draw` draws, as `render.frame` does.

use crate::draw::{CaptionState, CharState, FrameState};
use crate::life::{self, Life};
use crate::lipsync::{self, CharTime, Pcm};
use crate::rng::Rng;
use anyhow::{Result, bail};
use std::collections::BTreeMap;

pub const FPS: f64 = 30.0;
pub const LEAD_IN: f64 = 1.2;
pub const TAIL: f64 = 1.8;
pub const GAP: (f64, f64) = (0.35, 0.7);
pub const SWAP: f64 = 0.2;
pub const LEAD: f64 = 0.35;
pub const CAPTION_HOLD: f64 = 0.4;
pub const SLOTS: [&str; 2] = ["ada", "bram"];
/// Blinks and weight shifts are laid out this far (13:14:4a: from zero with no end in sight).
pub const FOREVER: f64 = 6.0 * 3600.0;

/// Pupil offsets (drawing px) per slot: toward the partner, down to the mug, away in thought.
pub const GAZE: [[[f64; 2]; 3]; 2] = [
    [[6.5, 0.0], [4.0, 12.0], [-3.0, -7.0]],
    [[-6.5, 0.0], [-5.0, 13.0], [3.0, -7.0]],
];
const PARTNER: usize = 0;
const MUG: usize = 1;
const AWAY: usize = 2;

const TALK: [char; 8] = ['C', 'B', 'D', 'E', 'B', 'H', 'F', 'C'];

pub fn viseme(v: char) -> &'static str {
    match v {
        'X' => "smile",
        'A' => "closed",
        'B' | 'G' => "small",
        'C' | 'D' | 'H' => "wide",
        _ => "O",
    }
}

/// A frame time on the 30 fps grid at or after `t`.
pub fn on_frame(t: f64) -> f64 {
    (t * FPS - 1e-6).ceil() / FPS
}

pub trait Lerp: Copy + PartialEq {
    fn lerp(a: Self, b: Self, u: f64) -> Self;
}

impl Lerp for f64 {
    fn lerp(a: f64, b: f64, u: f64) -> f64 {
        a + (b - a) * u
    }
}

impl Lerp for [f64; 2] {
    fn lerp(a: [f64; 2], b: [f64; 2], u: f64) -> [f64; 2] {
        [a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u]
    }
}

/// Eased interpolation through (time, value) keys (`flat2d.track`).
#[derive(Clone, Debug)]
pub struct Curve<V: Lerp> {
    pub keys: Vec<(f64, V)>,
}

impl<V: Lerp> Curve<V> {
    pub fn new(v: V) -> Self {
        Curve {
            keys: vec![(0.0, v)],
        }
    }

    pub fn at(&self, t: f64) -> V {
        let k = &self.keys;
        if t <= k[0].0 {
            return k[0].1;
        }
        let i = k.partition_point(|p| p.0 < t); // first key at or after t
        if i == k.len() {
            return k[i - 1].1;
        }
        let ((t0, v0), (t1, v1)) = (k[i - 1], k[i]);
        let u = if t1 > t0 {
            life::ease((t - t0) / (t1 - t0))
        } else {
            1.0
        };
        V::lerp(v0, v1, u)
    }

    /// From `t0` on, the curve holds its value there and then goes through `keys` (all at or after `t0`); keys it
    /// had from `t0` on are dropped. Nothing before `t0` changes (13:14:4e).
    pub fn from(&mut self, t0: f64, keys: &[(f64, V)]) {
        let v = self.at(t0);
        self.keys.retain(|k| k.0 < t0);
        self.keys.push((t0, v));
        for &(t, x) in keys {
            debug_assert!(t >= t0);
            self.keys.push((t.max(t0), x));
        }
    }

    /// A key at `h` with the curve's value there, so keys added later at or after `h` change nothing before it.
    pub fn anchor(&mut self, h: f64) {
        if self.keys.iter().any(|k| k.0 == h) {
            return;
        }
        let v = self.at(h);
        let i = self.keys.partition_point(|k| k.0 < h);
        self.keys.insert(i, (h, v));
    }
}

/// A line's audio, its character times and its measured M, B and P moments (seconds into the line).
#[derive(Clone, Debug)]
pub struct Voice {
    pub pcm: Pcm,
    pub chars: Vec<CharTime>,
    pub bilabials: Vec<f64>,
}

/// One transcript line as `prep` leaves it (`lines/NN.json`), with its audio for a voiced date.
#[derive(Clone, Debug)]
pub struct Line {
    pub i: usize,
    pub speaker: String,
    pub text: String,
    pub seconds: f64,
    pub action: String,
    pub chunk: Option<i64>,
    pub gap_before: Option<f64>,
    pub voice: Option<Voice>,
}

/// A line where it was placed.
#[derive(Clone, Debug)]
pub struct Placed {
    pub i: usize,
    pub who: usize,
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// A spoken stretch: its start and end and the mouth shape from each moment on.
pub type Speech = (f64, f64, Vec<(f64, char)>);

/// Everything one character does.
#[derive(Clone, Debug)]
pub struct Track {
    pub speech: Vec<Speech>,
    pub stress: Vec<f64>,
    pub emph: Vec<(f64, f64)>,
    pub nods_raw: Vec<f64>,
    pub nods: Vec<f64>,
    pub blinks: Vec<f64>,
    pub sched: Vec<(f64, String)>,
    pub look: Curve<[f64; 2]>,
    pub lean: Curve<f64>,
    pub tilt: Curve<f64>,
    pub talk: Curve<f64>,
    pub shift: Curve<[f64; 2]>,
    pub life: Life,
    pub busy_until: f64,
    pub last_sip: f64,
}

impl Track {
    fn new(seed: u64, slot: usize) -> Track {
        let name = SLOTS[slot];
        let life = life::plan(slot, &mut Rng::keyed(&format!("{seed}:{name}:life")));
        let mut br = Rng::keyed(&format!("{seed}:{name}:blinks"));
        let mut blinks = Vec::new();
        let mut b = br.uniform(0.5, 2.0);
        while b < FOREVER {
            blinks.push(b);
            b += br.uniform(2.5, 5.5);
        }
        let shift = Curve {
            keys: life::shifts(FOREVER, &mut Rng::keyed(&format!("{seed}:{name}:shifts"))),
        };
        Track {
            speech: vec![],
            stress: vec![],
            emph: vec![],
            nods_raw: vec![],
            nods: vec![],
            blinks,
            sched: vec![(0.0, "rest".into())],
            look: Curve::new(GAZE[slot][PARTNER]),
            lean: Curve::new(0.0),
            tilt: Curve::new(0.0),
            talk: Curve::new(0.0),
            shift,
            life,
            busy_until: 0.0,
            last_sip: -99.0,
        }
    }

    fn anchor(&mut self, h: f64) {
        self.look.anchor(h);
        self.lean.anchor(h);
        self.tilt.anchor(h);
        self.talk.anchor(h);
    }

    /// A sip starting at `s`: a character with a drawn sip lifts the mug to its lips, one without cradles it.
    fn sip(&mut self, slot: usize, s: f64, drawn: bool) -> f64 {
        let steps: Vec<(f64, &str)> = if drawn {
            vec![
                (s + 0.45, "hold"),
                (s + 0.95, "sip"),
                (s + 2.55, "hold"),
                (s + 2.95, "rest"),
            ]
        } else {
            vec![(s + 0.45, "hold"), (s + 3.4, "rest")]
        };
        let end = steps.last().unwrap().0;
        self.sched
            .extend(steps.into_iter().map(|(t, p)| (t, p.to_string())));
        let g = GAZE[slot];
        self.look.from(
            s + 0.2,
            &[
                (s + 0.45, g[MUG]),
                (end - 0.5, g[MUG]),
                (end - 0.25, g[PARTNER]),
            ],
        );
        self.busy_until = end + 0.1;
        self.last_sip = s;
        end
    }

    pub fn speaking(&self, t: f64) -> Option<char> {
        for (s, e, seq) in &self.speech {
            if *s <= t && t <= *e {
                if seq.is_empty() {
                    return Some('B');
                }
                let i = ((t - s) * FPS)
                    .round_ties_even()
                    .clamp(0.0, (seq.len() - 1) as f64) as usize;
                return Some(seq[i].1);
            }
        }
        None
    }

    fn blink(&self, t: f64) -> f64 {
        let a = self.blinks.partition_point(|b| *b < t - 8.0 / FPS);
        for &b in &self.blinks[a..] {
            let f = (t - b) * FPS;
            if f < 0.0 {
                break;
            }
            if f < 2.0 {
                return 0.5 + 0.5 * f / 2.0;
            }
            if f < 4.0 {
                return 1.0;
            }
            if f < 7.0 {
                return 1.0 - (f - 4.0) / 3.0;
            }
        }
        0.0
    }

    fn pose_at(&self, t: f64) -> (&str, &str, f64) {
        for w in self.sched.windows(2) {
            let ((_, p0), (t1, p1)) = (&w[0], &w[1]);
            if t < t1 - SWAP {
                return (p0, p0, 0.0);
            }
            if t < *t1 {
                return (p0, p1, (t - (t1 - SWAP)) / SWAP);
            }
        }
        let l = &self.sched.last().unwrap().1;
        (l, l, 0.0)
    }
}

/// A captioned line's mouth: one shape a frame, open shapes through each word's share, shut between words.
pub fn talk_cycle(text: &str, start: f64, dur: f64, rng: &mut Rng) -> Vec<(f64, char)> {
    let words = text.split_whitespace().count().max(1);
    let slot = dur / words as f64;
    let n = ((dur * FPS).round_ties_even() as usize).max(1);
    (0..n)
        .map(|f| {
            let u = f as f64 / FPS;
            let k = ((u / slot) as usize).min(words - 1);
            let within = (u - k as f64 * slot) / slot;
            let s = if within > 0.82 {
                'A'
            } else if within < 0.06 {
                'B'
            } else {
                TALK[(k * 3 + (within * 3.0) as usize + rng.below(2) as usize) % TALK.len()]
            };
            (start + u, s)
        })
        .collect()
}

/// A captioned line's stresses: about every other word start.
pub fn word_stresses(text: &str, start: f64, dur: f64, rng: &mut Rng) -> Vec<f64> {
    let words = text.split_whitespace().count().max(1);
    let slot = dur / words as f64;
    (0..words)
        .filter(|k| k % 2 == 0 && rng.random() < 0.8)
        .map(|k| start + k as f64 * slot + 0.05)
        .collect()
}

/// A quick dip and settle after each stress (`take2.pulse`).
fn pulse(t: f64, times: &[f64]) -> f64 {
    times
        .iter()
        .filter_map(|s| {
            let u = (t - s + 0.06) / 0.28;
            (0.0..=1.0)
                .contains(&u)
                .then(|| (std::f64::consts::PI * u).sin() * (1.0 - 0.4 * u))
        })
        .fold(0.0, f64::max)
}

/// The drawing shown through a swap: the outgoing pose, a drawn in-between where the atlas has one, the new pose.
pub fn shown<'a>(has: &dyn Fn(&str) -> bool, p0: &'a str, p1: &'a str, u: f64) -> &'a str {
    let mid = match (p0, p1) {
        ("rest", "raise") | ("raise", "rest") => Some("mid"),
        ("hold", "sip") | ("sip", "hold") => Some("mid_sip"),
        _ => None,
    };
    match mid {
        Some(m) if p0 != p1 && has(m) => {
            if u < 0.3 {
                p0
            } else if u < 0.75 {
                // the in-between's name lives as long as the program
                if m == "mid" { "mid" } else { "mid_sip" }
            } else {
                p1
            }
        }
        _ => {
            if u >= 0.5 {
                p1
            } else {
                p0
            }
        }
    }
}

/// The date's performance so far.
#[derive(Clone, Debug)]
pub struct Plan {
    pub seed: u64,
    pub sippers: [bool; 2],
    pub raisers: [bool; 2],
    pub names: [String; 2],
    pub captions: bool,
    pub tracks: [Track; 2],
    pub lines: Vec<Placed>,
    horizon: f64,
    last: Option<(f64, Option<i64>)>,
    ended: Option<f64>,
}

impl Plan {
    /// `names` are the characters' display names for captions (the slot's name, title-cased, when empty).
    pub fn new(
        seed: u64,
        sippers: [bool; 2],
        raisers: [bool; 2],
        names: [String; 2],
        captions: bool,
    ) -> Plan {
        Plan {
            seed,
            sippers,
            raisers,
            names,
            captions,
            tracks: [Track::new(seed, 0), Track::new(seed, 1)],
            lines: vec![],
            horizon: 0.0,
            last: None,
            ended: None,
        }
    }

    /// Every frame before this time is final (13:14:4b).
    pub fn horizon(&self) -> f64 {
        self.ended.unwrap_or(self.horizon)
    }

    /// The video's length once the date has ended.
    pub fn seconds(&self) -> Option<f64> {
        self.ended
    }

    /// The date has ended: the tail after the last line (13:14:4b).
    pub fn end(&mut self) {
        let last = self.lines.last().map_or(0.0, |l| l.end);
        self.ended = Some(last + TAIL);
    }

    fn rng(&self, k: usize, what: &str) -> Rng {
        Rng::keyed(&format!("{}:line{k}:{what}", self.seed))
    }

    /// Adds the next line of the date.
    pub fn push(&mut self, m: Line) -> Result<()> {
        if self.ended.is_some() {
            bail!("the date has ended");
        }
        let who = match SLOTS.iter().position(|s| *s == m.speaker) {
            Some(w) => w,
            None => bail!("line {}: unknown speaker {}", m.i, m.speaker),
        };
        let other = 1 - who;
        let k = self.lines.len();
        let prev_h = self.horizon;
        let t = match self.last {
            None => LEAD_IN,
            Some((end, chunk)) => {
                let same = chunk.is_some() && chunk == m.chunk;
                end + match (same, m.gap_before) {
                    (true, Some(g)) => g.clamp(0.15, 1.2), // 5:4:21i: the voices' own pause
                    _ => self.rng(k, "gap").uniform(GAP.0, GAP.1),
                }
            }
        };
        let start = on_frame(t.max(self.tracks[who].busy_until + 0.15)); // 5:4:21j: on a frame
        let dur = m.seconds;
        let end = start + dur;
        let (shapes, st) = match &m.voice {
            Some(v) => {
                let x = v.pcm.float();
                (
                    lipsync::shapes(&x, v.pcm.sr, &v.chars, &v.bilabials, start),
                    lipsync::stresses(&v.pcm, start),
                )
            }
            None => (
                talk_cycle(&m.text, start, dur, &mut self.rng(k, "talk")),
                word_stresses(&m.text, start, dur, &mut self.rng(k, "stress")),
            ),
        };
        let emph = life::emphases(&st, &mut self.rng(k, "emph"));
        let lead = (start - LEAD).max(prev_h);
        let (mut tilt, mut glance) = (self.rng(k, "tilt"), self.rng(k, "glance"));
        let (mut nod_rng, mut sip_rng) = (self.rng(k, "nods"), self.rng(k, "sip"));
        let (raise, sip_drawn, other_sips) =
            (self.raisers[who], self.sippers[who], self.sippers[other]);
        {
            let tr = &mut self.tracks[who];
            tr.speech.push((start, end, shapes));
            tr.stress.extend(&st);
            tr.emph.extend(&emph);
            tr.talk
                .from(lead, &[(start + 0.25, 1.0), (end, 1.0), (end + 0.8, 0.0)]);
            tr.blinks
                .insert(tr.blinks.partition_point(|b| *b < end + 0.15), end + 0.15);
            let lean = if m.action == "lean_in" { 3.0 } else { 1.6 };
            tr.lean.from(
                lead,
                &[(start + 0.55, lean), (end, lean * 0.8), (end + 1.0, 0.0)],
            );
            let (a, b) = (tilt.uniform(-2.5, 2.5), tilt.uniform(-2.0, 2.0));
            tr.tilt.from(lead, &[(start + 0.2, a), (end, b)]);
            let g = GAZE[who];
            if glance.random() < 0.3 && dur > 2.5 {
                tr.look.from(
                    start - 0.05,
                    &[
                        (start + 0.15, g[AWAY]),
                        (start + 0.75, g[AWAY]),
                        (start + 0.95, g[PARTNER]),
                    ],
                );
            }
            match m.action.as_str() {
                "gesture" if dur > 1.6 && tr.busy_until < start && raise => {
                    let s = start + 0.25;
                    let e = (s + 1.4).max(end - 0.15);
                    tr.sched.push((s, "raise".into()));
                    tr.sched.push((e, "rest".into()));
                    tr.busy_until = e + 0.1;
                }
                "sip" if tr.busy_until < end => {
                    tr.sip(who, end + 0.15, sip_drawn);
                }
                "nod" => tr.nods_raw.push(end + 0.05),
                "laugh" => {
                    tr.stress.extend([end + 0.05, end + 0.3, end + 0.55]);
                    tr.emph
                        .extend([(end + 0.05, 0.7), (end + 0.3, 0.6), (end + 0.55, 0.5)]);
                }
                _ => {}
            }
        }
        {
            let lt = &mut self.tracks[other];
            if m.action == "laugh" {
                lt.stress.push(end + 0.2);
                lt.emph.push((end + 0.2, 0.6));
            }
            for s in st.iter().skip(1) {
                if nod_rng.random() < 0.18 {
                    lt.nods_raw.push(s + 0.1);
                }
            }
            // 13:14:4b: a listener's sip needs 3.5 s of the line left, whoever speaks next
            if dur > 5.0
                && lt.busy_until < start
                && start - lt.last_sip > 30.0
                && sip_rng.random() < 0.6
            {
                let s = start + 1.0;
                if s + 3.5 < end {
                    lt.sip(other, s, other_sips);
                }
            }
        }
        let h = on_frame(end);
        for tr in self.tracks.iter_mut() {
            tr.stress.sort_by(f64::total_cmp);
            tr.emph.sort_by(|a, b| a.0.total_cmp(&b.0));
            tr.nods = life::thin(&tr.nods_raw, life::NOD_GAP);
            tr.sched.sort_by(|a, b| a.0.total_cmp(&b.0));
            tr.anchor(h);
        }
        self.lines.push(Placed {
            i: m.i,
            who,
            start,
            end,
            text: m.text,
        });
        self.last = Some((end, m.chunk));
        self.horizon = h;
        Ok(())
    }

    fn name(&self, who: usize) -> String {
        if self.names[who].is_empty() {
            let s = SLOTS[who];
            s[..1].to_uppercase() + &s[1..]
        } else {
            self.names[who].clone()
        }
    }

    /// The caption showing at `t`, if any (13:4:2a).
    pub fn caption_at(&self, t: f64) -> Option<CaptionState> {
        let l = self
            .lines
            .iter()
            .find(|l| l.start <= t && t <= l.end + CAPTION_HOLD)?;
        let u = ((t - l.start) / (l.end - l.start).max(1e-6)).clamp(0.0, 1.0);
        Some(CaptionState {
            name: self.name(l.who),
            lines: crate::caption::page_at(&crate::caption::pages(&l.text), u),
        })
    }

    /// The frame at `t` as `render.frame` records it; `has[slot](pose)` says whether that seat's atlas has a drawing.
    pub fn state(&self, t: f64, has: [&dyn Fn(&str) -> bool; 2]) -> FrameState {
        let mut chars = BTreeMap::new();
        for (slot, tr) in self.tracks.iter().enumerate() {
            let (p0, p1, u) = tr.pose_at(t);
            let vis = tr.speaking(t);
            let bob = pulse(t, &tr.stress);
            let side = if slot == 0 { 1.0 } else { -1.0 };
            let since = tr.sched[1..]
                .iter()
                .filter(|(t1, _)| t1 - SWAP / 2.0 <= t)
                .map(|(t1, _)| t - t1)
                .fold(None, |m: Option<f64>, v| Some(m.map_or(v, |m| m.min(v))))
                .unwrap_or(9.0);
            let mo = life::motion(
                t,
                &tr.life,
                tr.talk.at(t),
                tr.lean.at(t),
                tr.shift.at(t),
                tr.tilt.at(t) * 0.6,
                &tr.emph,
                &tr.nods,
                since,
            );
            let cur = shown(has[slot], p0, p1, u).to_string();
            let sipping = cur == "sip";
            let bl = tr.blink(t);
            let lid = if sipping {
                0.6
            } else if bl >= 0.7 {
                1.0
            } else if bl > 0.3 {
                0.45
            } else {
                0.0
            };
            let mouth = if sipping {
                "closed"
            } else {
                vis.map_or("smile", viseme)
            };
            let brow = 9.0 * bob + if vis.is_some() { 3.0 } else { 0.0 };
            chars.insert(
                SLOTS[slot].to_string(),
                CharState {
                    pose: cur,
                    lean: side * mo.lean,
                    lift: mo.lift,
                    rot: -side * mo.head_tilt,
                    drop: mo.head_drop,
                    look: tr.look.at(t),
                    lid,
                    brow,
                    mouth: mouth.into(),
                },
            );
        }
        let caption = if self.captions {
            self.caption_at(t)
        } else {
            None
        };
        FrameState { chars, caption }
    }
}
