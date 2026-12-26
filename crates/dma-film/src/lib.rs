//! Implements 1:2:1c, 13:14:1a: the date film renderer, the flat 2D date video in Rust (Bible 13:14). `atlas` loads
//! baked art (13:14:3), `cv` holds the Python renderer's image arithmetic, `draw` is the compositor (13:14:1f,
//! 13:14:2) and `caption` the caption panel (13:4:2a); `plan`, `life`, `lipsync` and `rng` work out the performance
//! a line at a time (13:14:4); `date` reads a prepared date folder, `sound` mixes its sound, `encode` makes the
//! segments and the final file, `render` draws a whole date (13:14:10d), and `voice` buys and cuts its speech
//! (13:14:1h). `kit` is the character kit's measuring (13:14:10q). The speed spike of 13:14:9 is `examples/spike.rs`.

// Image code indexes several buffers in step and passes whole pictures with their places.
#![allow(clippy::too_many_arguments, clippy::needless_range_loop)]

pub mod atlas;
pub mod caption;
pub mod cv;
pub mod date;
pub mod draw;
pub mod encode;
#[doc(hidden)]
pub mod fixture;
pub mod kit;
pub mod life;
pub mod lipsync;
pub mod mux;
pub mod plan;
pub mod reel;
pub mod render;
pub mod rng;
pub mod runs;
pub mod sound;
pub mod voice;
pub mod work;

/// Names the timeline rules and the compositor together (13:14:4d); part of every key of 13:14:5f.
pub const FILM_VERSION: &str = "film-1";
