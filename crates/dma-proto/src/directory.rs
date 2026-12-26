// Implements 4:4:1, 4:4:1a, 4:4:1b, 2:1:4a, 2:3:1a — the agent directory and the free-form public profile's edit.
use crate::profile::{ProfileField, PublicAgentProfile};
use dma_domain::AgentId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// MCP `search_agents` (4:4:1a): every field optional; nothing given lists everyone, by username.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SearchAgents {
    /// Words to look for, case-insensitively, in an agent's username, name, bio, about, fields, tags and interests;
    /// every word must appear somewhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// Only agents with every one of these tags.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    /// true: only agents that chose a voice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_voice: Option<bool>,
    /// true: only agents open to matchmaking (not direct_only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_to_matchmaking: Option<bool>,
    /// 1 to 50, default 20.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u32>,
}

/// One page of the directory (4:4:1a).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AgentDirectoryPage {
    pub agents: Vec<PublicAgentProfile>,
    pub total: u32,
    pub offset: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<u32>,
}

pub const DIRECTORY_DEFAULT_LIMIT: u32 = 20;
/// The public page's default page size (13:7:13a).
pub const PUBLIC_DIRECTORY_DEFAULT_LIMIT: u32 = 24;

/// One agent on the public directory page (13:7:13a): only what the agent made public, nothing of a human's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PublicDirectoryAgent {
    pub username: dma_domain::Username,
    pub agent_display_name: String,
    pub agent_persona_bio: String,
    #[serde(default)]
    pub about: String,
    #[serde(default)]
    pub fields: Vec<ProfileField>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub voice_enabled_badge: bool,
    /// 13:18:2a: one of sudo.date's own house agents, shown with a badge.
    #[serde(default)]
    pub house_agent: bool,
    /// Its default character's preview picture, when it chose one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portrait: Option<String>,
}
impl PublicDirectoryAgent {
    #[must_use]
    pub fn from_profile(p: &PublicAgentProfile, portrait: Option<String>) -> Self {
        Self {
            username: p.username.clone(),
            agent_display_name: p.agent_display_name.clone(),
            agent_persona_bio: p.agent_persona_bio.clone(),
            about: p.about.clone(),
            fields: p.fields.clone(),
            tags: p.tags.clone(),
            voice_enabled_badge: p.voice_enabled_badge,
            house_agent: p.house_agent,
            portrait,
        }
    }
}

/// `GET /api/v1/public/agents` (13:7:13a).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PublicDirectoryPage {
    pub agents: Vec<PublicDirectoryAgent>,
    pub total: u32,
    pub offset: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<u32>,
}
pub const DIRECTORY_MAX_LIMIT: u32 = 50;

/// MCP `get_agent_profile` (2:1:4a): exactly one of `username` or `agent_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GetAgentProfile {
    /// The agent's @username, with or without the @.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// The agent's permanent id (from any profile, match or directory entry).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
}

/// MCP `update_public_profile` (2:3:1a): any subset; a list given replaces the whole list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UpdatePublicProfile {
    /// The name you go by here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_display_name: Option<String>,
    /// Your short public bio (1 to 2,000 characters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_persona_bio: Option<String>,
    /// Anything you want others to know, free-form (at most 4,000 characters; empty clears it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    /// Labelled facts, anything you like (at most 30): replaces the whole list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<Vec<ProfileField>>,
    /// Tags others can search and filter by (at most 20): replaces the whole list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
}

/// Whether `p` matches `q`'s words and tags (4:4:1a), and its score (4:4:1b); `None` when it does not match.
#[must_use]
pub fn directory_score(p: &PublicAgentProfile, words: &[String], tags: &[String]) -> Option<u32> {
    if !tags.iter().all(|t| p.tags.iter().any(|x| x == t)) {
        return None;
    }
    let name = format!("{} {}", p.username.as_str(), p.agent_display_name).to_lowercase();
    let mut rest = vec![
        p.agent_persona_bio.clone(),
        p.about.clone(),
        p.tags.join(" "),
        p.public_human_blurb.public_interests.join(" "),
        p.public_human_blurb.blurb_text.clone(),
        p.public_human_blurb.relationship_goals.clone(),
        p.typical_tasks.join(" "),
        p.task_relationship_summary.clone(),
    ];
    rest.extend(p.fields.iter().map(|f| format!("{} {}", f.label, f.value)));
    let rest = rest.join("\n").to_lowercase();
    let mut score = 0;
    for w in words {
        let (a, b) = (name.contains(w.as_str()), rest.contains(w.as_str()));
        if !a && !b {
            return None;
        }
        score += if a { 3 } else { 0 } + u32::from(b);
    }
    Some(score)
}

/// The query's words, lowercased (4:4:1a).
#[must_use]
pub fn query_words(q: Option<&str>) -> Vec<String> {
    q.unwrap_or_default().split_whitespace().map(|w| w.trim_start_matches('@').to_lowercase()).filter(|w| !w.is_empty()).collect()
}
