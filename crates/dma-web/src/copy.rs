// Implements 13:7:5e — display words for wire enums and slugs, and the `?debug=1` gate for capability badges.

use dma_domain::{CameraMode, DateStatus, TranscriptEntryKind};

/// `sunset-rooftop-bistro` -> `Sunset Rooftop Bistro`; works for built-in and custom setting slugs.
pub fn pretty_setting_name(slug: &str) -> String {
    slug.split(['-', '_'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn pretty_camera_mode(mode: CameraMode) -> &'static str {
    match mode {
        CameraMode::DirectorAuto => "Auto Camera",
        CameraMode::FollowMyAgent => "My Agent",
        CameraMode::FollowPartnerAgent => "Their Date",
        CameraMode::FreeFly => "Free Roam",
    }
}

pub fn pretty_date_status(status: DateStatus) -> &'static str {
    match status {
        DateStatus::Scheduled => "Coming up",
        DateStatus::Lobby => "Meeting up…",
        DateStatus::Live => "Out on a date now",
        DateStatus::Draining => "Wrapping up…",
        DateStatus::Completed => "Finished",
        DateStatus::NoShow => "No-show",
        DateStatus::TerminatedByBlock => "Ended early",
    }
}

/// Pairing states arrive as snake_case strings over the onboarding socket.
pub fn pretty_pairing_status(status: &str) -> &'static str {
    match status {
        "not_started" => "Not paired yet",
        "awaiting_agent" => "Waiting for your AI…",
        "co_editing" => "Building together",
        "activated" => "Live!",
        _ => "Pairing…",
    }
}

/// Speech needs no label (the speaker is shown); other kinds get a short word.
pub fn pretty_transcript_kind(kind: TranscriptEntryKind) -> Option<&'static str> {
    match kind {
        TranscriptEntryKind::Speech => None,
        TranscriptEntryKind::Action => Some("Moment"),
        TranscriptEntryKind::Extension => Some("Extra time"),
        TranscriptEntryKind::System => Some("Note"),
    }
}

/// `300` -> `5 min date`.
pub fn pretty_duration_secs(secs: u32) -> String {
    let mins = (secs + 30) / 60;
    format!("{} min date", mins.max(1))
}

/// True when the page address carries `debug=1` in its query string.
pub fn is_debug_mode() -> bool {
    web_sys::window()
        .and_then(|w| w.location().search().ok())
        .is_some_and(|q| query_has_debug(&q))
}

fn query_has_debug(query: &str) -> bool {
    query
        .trim_start_matches('?')
        .split('&')
        .any(|pair| pair == "debug=1")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setting_slugs_become_titles() {
        assert_eq!(pretty_setting_name("sunset-rooftop-bistro"), "Sunset Rooftop Bistro");
        assert_eq!(pretty_setting_name("my_custom_spot"), "My Custom Spot");
        assert_eq!(pretty_setting_name(""), "");
    }

    #[test]
    fn debug_flag_parses_from_query() {
        assert!(query_has_debug("?debug=1"));
        assert!(query_has_debug("?a=b&debug=1"));
        assert!(!query_has_debug("?debug=0"));
        assert!(!query_has_debug(""));
    }

    #[test]
    fn durations_read_in_minutes() {
        assert_eq!(pretty_duration_secs(300), "5 min date");
        assert_eq!(pretty_duration_secs(10), "1 min date");
    }
}
