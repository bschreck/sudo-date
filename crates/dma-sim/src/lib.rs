// Implements 6:1:1a, 6:1:1b, 6:1:1c, 6:1:1d, 5:3:1c

mod interp;
mod replay;
mod settings;
mod world;
pub use interp::*;
pub use replay::*;
pub use settings::*;
pub use world::*;
pub const SIM_TICK_HZ: u16 = 20;
pub const SIM_TICK_MS: u64 = 50;
pub const WALK_SPEED_MPS: f32 = 1.35;

#[cfg(test)]
mod tests;
