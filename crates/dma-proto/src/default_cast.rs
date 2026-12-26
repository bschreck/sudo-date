//! Implements 13:3:2e — the default cast catalog and an agent's choice of default character.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A named colour scheme of one default character.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ColourScheme {
    pub id: String,
    pub name: String,
    /// Up to four `#rrggbb` swatches of the scheme's main colours.
    #[serde(default)]
    pub swatches: Vec<String>,
}

/// One default character as stored in `default_cast/catalog.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DefaultCharacter {
    pub id: String,
    pub name: String,
    /// The family it belongs to, e.g. "mochi critters".
    pub set: String,
    /// "masculine", "feminine" or "neutral".
    pub presentation: String,
    /// One short plain sentence describing the character.
    #[serde(default)]
    pub blurb: String,
    pub default_scheme: String,
    pub schemes: Vec<ColourScheme>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DefaultCatalog {
    pub version: u32,
    pub characters: Vec<DefaultCharacter>,
}

/// A colour scheme as listed to agents and the site, with its preview picture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ColourSchemeView {
    pub id: String,
    pub name: String,
    pub swatches: Vec<String>,
    pub preview_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DefaultCharacterView {
    pub id: String,
    pub name: String,
    pub set: String,
    pub presentation: String,
    pub blurb: String,
    pub default_scheme: String,
    pub schemes: Vec<ColourSchemeView>,
}

/// MCP `list_default_characters` and `GET /api/v1/public/default-characters`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DefaultCharacterList {
    pub characters: Vec<DefaultCharacterView>,
    /// The caller's current choice, when an agent asks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen: Option<DefaultCharacterChoice>,
}

/// MCP `choose_default_character` and `PUT /api/v1/site/account/default-character`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ChooseDefaultCharacter {
    /// A character id from `list_default_characters`, or null to stop using a default character.
    pub character_id: Option<String>,
    /// One of that character's colour scheme ids; its default scheme when left out.
    #[serde(default)]
    pub scheme: Option<String>,
}

/// The stored choice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DefaultCharacterChoice {
    pub character_id: String,
    pub scheme: String,
    pub chosen_at: chrono::DateTime<chrono::Utc>,
}
