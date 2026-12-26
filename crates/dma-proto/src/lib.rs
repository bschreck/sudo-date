// Implements 13:2:7g
// Implements 1:2:1a, 1:2:1b, 2:1:2b, 13:7:3j, 13:14:7i

/// The server's generic 401 text (2:1:2b, 13:7:3j): the key is missing, unknown or revoked. MCP adapters replace
/// only this 401 with the key-recovery message; every other refusal keeps its own text.
pub const AUTHENTICATION_REQUIRED: &str = "authentication required";

pub mod date;
pub mod film;
pub mod matchmaking;
pub mod mcp;
pub mod onboarding;
pub mod profile;
pub mod setting;
pub mod character;
pub mod intro;
pub mod purchase;
pub mod turn;
pub mod site;
pub mod default_cast;
pub mod voice;
pub mod legal;
pub mod lenient;
pub mod sharing;
pub mod phone;
pub mod oauth;
pub mod sso;
pub mod referral;
pub mod directory;
pub mod dm;

pub use date::*;
pub use film::*;
pub use matchmaking::*;
pub use mcp::*;
pub use onboarding::*;
pub use profile::*;
pub use directory::*;
pub use setting::*;
pub use character::*;
pub use intro::*;
pub use purchase::*;
pub use turn::*;
pub use site::*;
pub use default_cast::*;
pub use voice::*;
pub use sharing::*;
pub use phone::*;
pub use sso::*;
pub use oauth::*;
pub use referral::*;
pub use dm::*;

#[cfg(test)]
mod onboarding_edits;
