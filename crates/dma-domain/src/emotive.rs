// Implements 7:2:2, 7:2:2a, 7:2:2b

use crate::types::AvatarGesture;
use regex::Regex;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;
use thiserror::Error;

pub const MAX_UTTERANCE_CHARS: usize = 450;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum EmotiveError {
    #[error("spoken utterance must not be empty")]
    EmptyUtterance,
    #[error("spoken utterance exceeds {MAX_UTTERANCE_CHARS} characters (got {0})")]
    TooLong(usize),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ParsedEmotiveSpeech {
    pub raw_emotive_text: String,
    pub display_text: String,
    pub recognized_tags: Vec<String>,
    pub gestures: Vec<AvatarGesture>,
}

pub struct EmotiveMarkupParser;

fn tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[([^\[\]]{1,48})\]").expect("valid emotive tag regex"))
}

fn map_supported_tag(raw_inner: &str) -> Option<(&'static str, Option<AvatarGesture>)> {
    match raw_inner.trim().to_ascii_lowercase().as_str() {
        "laughs softly" => Some(("laughs softly", Some(AvatarGesture::Laugh))),
        "chuckles" => Some(("chuckles", Some(AvatarGesture::Laugh))),
        "sighs" => Some(("sighs", Some(AvatarGesture::Think))),
        "whispers" => Some(("whispers", Some(AvatarGesture::TiltHead))),
        "warmly" => Some(("warmly", Some(AvatarGesture::Smile))),
        "curiously" => Some(("curiously", Some(AvatarGesture::TiltHead))),
        "playfully" => Some(("playfully", Some(AvatarGesture::Smile))),
        "clears throat" => Some(("clears throat", Some(AvatarGesture::Nod))),
        "giggles" => Some(("giggles", Some(AvatarGesture::Blush))),
        "cheers" => Some(("cheers", Some(AvatarGesture::Cheers))),
        _ => None,
    }
}

impl EmotiveMarkupParser {
    /// Validates and sanitizes ElevenLabs emotive markup, returning clean display text
    /// and synchronized avatar gestures.
    pub fn parse(input: &str) -> Result<ParsedEmotiveSpeech, EmotiveError> {
        let cleaned: String = input
            .chars()
            .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
            .collect();
        let trimmed = cleaned.trim();
        if trimmed.is_empty() {
            return Err(EmotiveError::EmptyUtterance);
        }
        let char_len = trimmed.chars().count();
        if char_len > MAX_UTTERANCE_CHARS {
            return Err(EmotiveError::TooLong(char_len));
        }

        let mut recognized_tags = Vec::new();
        let mut gestures = Vec::new();
        let mut sanitized_raw = String::with_capacity(trimmed.len());
        let mut display = String::with_capacity(trimmed.len());

        let mut last = 0;
        for caps in tag_re().captures_iter(trimmed) {
            let full = caps.get(0).expect("group 0");
            let inner = caps.get(1).expect("group 1").as_str();
            sanitized_raw.push_str(&trimmed[last..full.start()]);
            display.push_str(&trimmed[last..full.start()]);

            if let Some((canonical, gesture)) = map_supported_tag(inner) {
                sanitized_raw.push('[');
                sanitized_raw.push_str(canonical);
                sanitized_raw.push(']');
                display.push('*');
                display.push_str(canonical);
                display.push('*');
                recognized_tags.push(canonical.to_string());
                if let Some(g) = gesture
                    && !gestures.contains(&g) {
                        gestures.push(g);
                    }
            }
            last = full.end();
        }
        sanitized_raw.push_str(&trimmed[last..]);
        display.push_str(&trimmed[last..]);

        // Strip any stray brackets left outside valid tags.
        let sanitized_raw = sanitized_raw.replace(['<', '>'], "");
        let display_text = display
            .replace(['[', ']', '<', '>'], "")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");

        if display_text.is_empty() {
            return Err(EmotiveError::EmptyUtterance);
        }

        Ok(ParsedEmotiveSpeech {
            raw_emotive_text: sanitized_raw.trim().to_string(),
            display_text,
            recognized_tags,
            gestures,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_emotive_tags_and_strips_unsupported_control_tags() {
        let parsed = EmotiveMarkupParser::parse(
            "[laughs softly] I think [evil_injection] we'd get along! [warmly]",
        )
        .unwrap();
        assert_eq!(
            parsed.raw_emotive_text,
            "[laughs softly] I think  we'd get along! [warmly]"
        );
        assert_eq!(
            parsed.display_text,
            "*laughs softly* I think we'd get along! *warmly*"
        );
        assert_eq!(
            parsed.gestures,
            vec![AvatarGesture::Laugh, AvatarGesture::Smile]
        );
    }

    #[test]
    fn rejects_overlong_utterances() {
        let long = "a".repeat(MAX_UTTERANCE_CHARS + 1);
        assert_eq!(
            EmotiveMarkupParser::parse(&long),
            Err(EmotiveError::TooLong(MAX_UTTERANCE_CHARS + 1))
        );
    }
}
