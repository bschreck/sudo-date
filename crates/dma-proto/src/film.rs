// Implements 13:14:7g, 13:14:7h, 13:14:7i, 13:14:8h, 13:14:5i, 13:14:5j, 13:14:5k, 13:14:5m, 13:15:6g — the film renderer's worker API: what a film job's claim
// carries and what the server keeps of a film job.
use chrono::{DateTime, Utc};
use dma_domain::DateId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Why a film job is drawn (13:14:7i): the date's delivered video, or a shadow beside the Python one (13:14:8h).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum FilmPurpose {
    #[default]
    Main,
    Shadow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FilmStatus {
    /// Waiting for a worker: dispatched with a ticket, or for a `poll` worker.
    Queued,
    /// Claimed by the current try.
    Running,
    Done,
    Failed,
}

/// One line of the date as the film worker draws it (13:14:1b).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FilmLine {
    pub say: String,
    pub tone: String,
    pub action: String,
    /// 0 for the left seat (the requester, Ada's slot), 1 for the right.
    pub slot: usize,
}

/// A file the worker reads by its link (13:14:7i).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FilmFile {
    pub name: String,
    pub url: String,
}

/// `POST /api/v1/worker/film/claim` (13:14:7i): everything one try of a film job needs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FilmWork {
    pub date_id: DateId,
    /// This try; every later call quotes it as `?attempt=N`.
    pub attempt: u32,
    pub purpose: FilmPurpose,
    /// `whole`, `stretch` or `live` (13:14:7g).
    pub kind: String,
    pub voiced: bool,
    /// Seeds every choice of the date's performance (13:14:1b).
    pub seed: u64,
    pub scene: String,
    /// The characters' display names for captions, by seat.
    pub names: [String; 2],
    pub lines: Vec<FilmLine>,
    /// The date has ended: every line is known.
    pub ended: bool,
    /// The chosen voice per seat (13:9:1d); none means the seat's cast voice.
    pub voices: [Option<String>; 2],
    /// The scene pack's link.
    pub scene_pack: FilmFile,
    /// Each seat's atlas.
    pub atlases: [FilmFile; 2],
    pub song: Option<FilmFile>,
    /// Speech already kept (`dlg-<key>.json`, `tts-<key>.json`) and, for a shadow, `python-prep.tar` (13:14:8h).
    pub speech: Vec<FilmFile>,
    /// The first line said in `say_goodbye` (13:14:5j).
    #[serde(default)]
    pub goodbye_from: Option<usize>,
    /// The runs an earlier try kept (13:14:5i), from the first frame on, and their init.
    #[serde(default)]
    pub runs: Vec<FilmRunHeld>,
    #[serde(default)]
    pub init: Option<FilmFile>,
    /// What the art is (the scene pack's and atlases' objects), for the runs' key (13:14:5i).
    #[serde(default)]
    pub art: String,
    /// A streamed date drawn past the free cut: how many lines its recording keeps (13:15:6g).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_lines: Option<usize>,
    /// The date's live stream is paid: a voiced date is voiced a line or an exchange at a time (13:15:6g).
    #[serde(default)]
    pub stream: bool,
    /// The ElevenLabs key, handed only to a ticketed worker on a host that keeps no secrets of ours (13:14:7h,
    /// 13:14:7p); a worker given `ELEVENLABS_API_KEY` by its host uses that instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_key: Option<String>,
    /// 14:2:1x: a confessional clip draws only this seat's character, alone on its confessional set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solo: Option<usize>,
}

/// How a voiced date's lines are cut into runs of speech (13:14:5j): at most `lines` lines and `chars` characters
/// of voiced text a run (a longer line alone).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunCap {
    pub chars: usize,
    pub lines: usize,
}

/// 13:14:5b, 13:14:5m: four lines or about 45 s of video, whichever comes first.
pub const SPEECH_RUN: RunCap = RunCap {
    chars: 680,
    lines: 4,
};

/// The longest Text to Dialogue request (5:4:21i), and the cut of runs before 2026-12-10, which a shadow and speech
/// kept by then still follow (13:14:8h, 13:15:6g).
pub const SPEECH_RUN_CHARS: usize = 1800;
pub const LEGACY_RUN: RunCap = RunCap {
    chars: SPEECH_RUN_CHARS,
    lines: usize::MAX,
};

/// tone -> the v3 audio tag a line opens with when it opens with no tag of its own (`prep.TONE_TAG`, 5:4:21i).
pub const TONE_TAG: [(&str, &str); 9] = [
    ("warm", "warmly"),
    ("playful", "playfully"),
    ("curious", "curiously"),
    ("amused", "amused"),
    ("thoughtful", "thoughtfully"),
    ("shy", "shyly"),
    ("excited", "excited"),
    ("sincere", "sincerely"),
    ("wistful", "wistfully"),
];

/// The line as sent to ElevenLabs: its own text, opened by its tone's audio tag unless it opens with a tag.
pub fn voiced_text(say: &str, tone: &str) -> String {
    let say = say.trim();
    match TONE_TAG.iter().find(|(k, _)| *k == tone) {
        Some((_, tag)) if !say.starts_with('[') => format!("[{tag}] {say}"),
        _ => say.to_string(),
    }
}

/// 13:14:5m: a line's voiced length, the same on the server and the worker.
pub fn voiced_chars(say: &str, tone: &str) -> usize {
    voiced_text(say, tone).chars().count()
}

/// 13:14:5j: the runs of speech of a voiced date's lines (each line's voiced length): cut at `goodbye_from`, each
/// side greedily into runs within `cap` (a longer line alone). Each run is its lines' range.
pub fn speech_runs(
    sizes: &[usize],
    goodbye_from: Option<usize>,
    cap: RunCap,
) -> Vec<std::ops::Range<usize>> {
    let cut = goodbye_from.unwrap_or(sizes.len()).min(sizes.len());
    let mut out = vec![];
    for (a, b) in [(0, cut), (cut, sizes.len())] {
        let mut i = a;
        while i < b {
            let (mut j, mut n) = (i + 1, sizes[i]);
            while j < b && j - i < cap.lines && n + sizes[j] <= cap.chars && sizes[j] <= cap.chars {
                n += sizes[j];
                j += 1;
            }
            out.push(i..j);
            i = j;
        }
    }
    out
}

/// How many of the lines are in closed runs (13:14:5j): a run is closed when it holds `cap.lines` lines, when
/// another follows it on its side, when it is the side before the goodbyes once they have begun, or when the date
/// has ended.
pub fn closed_lines(
    sizes: &[usize],
    goodbye_from: Option<usize>,
    ended: bool,
    cap: RunCap,
) -> usize {
    if ended {
        return sizes.len();
    }
    let cut = goodbye_from.unwrap_or(usize::MAX);
    let runs = speech_runs(sizes, goodbye_from, cap);
    let mut closed = 0;
    for (k, r) in runs.iter().enumerate() {
        let next_same_side = runs
            .get(k + 1)
            .is_some_and(|n| (n.start >= cut) == (r.start >= cut));
        let before_goodbyes = r.end <= cut && goodbye_from.is_some();
        if next_same_side || before_goodbyes || r.len() >= cap.lines {
            closed = r.end;
        } else {
            break;
        }
    }
    closed
}

/// A run the server keeps (13:14:5i).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FilmRun {
    pub key: String,
    pub first: u64,
    pub frames: u64,
    /// How many of the date's lines it was drawn with, and their hash (13:14:5f).
    pub lines: usize,
    pub lines_hash: String,
}

/// A kept run as a claim hands it over, with its link.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FilmRunHeld {
    #[serde(flatten)]
    pub run: FilmRun,
    pub url: String,
}

/// `POST /api/v1/worker/film/{id}/lines/wait`: the date's lines as they are now (13:14:5k).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FilmLines {
    pub lines: Vec<FilmLine>,
    pub ended: bool,
    pub goodbye_from: Option<usize>,
    /// As `FilmWork::keep_lines` (13:15:6g).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_lines: Option<usize>,
    /// As `FilmWork::stream` (13:15:6g).
    #[serde(default)]
    pub stream: bool,
}

/// `POST /api/v1/worker/film/{id}/upload?attempt=N`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FilmUpload {
    pub name: String,
    pub size: u64,
}

/// The film side of a date's video, as the operator sees it (13:14:8h).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FilmJob {
    pub date_id: DateId,
    pub purpose: FilmPurpose,
    pub status: FilmStatus,
    pub voiced: bool,
    pub created_at: DateTime<Utc>,
    pub attempts: u32,
    pub failures: u32,
    pub dispatched_at: Option<DateTime<Utc>>,
    pub claimed_at: Option<DateTime<Utc>>,
    /// The current try's last sign of life (the claim or a progress report).
    pub seen_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub error: Option<String>,
    pub video_object: Option<String>,
    /// SHA-256 of the outstanding ticket, the try it is for, and when it expires.
    pub ticket_hash: Option<String>,
    pub ticket_attempt: Option<u32>,
    pub ticket_expires_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub progress: Option<crate::RenderProgress>,
    /// The kind the outstanding ticket was made for (13:14:7g).
    #[serde(default)]
    pub kind: Option<String>,
    /// The runs kept so far (13:14:5i).
    #[serde(default)]
    pub runs: Vec<FilmRun>,
    /// How many lines the date had when a try last paused: it is not started again mid-date before more come
    /// (13:14:5k).
    #[serde(default)]
    pub paused_with: Option<usize>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_runs_close_as_13_14_5j_says() {
        let s = [800, 800, 800, 800, 300, 300];
        let c = LEGACY_RUN;
        assert_eq!(speech_runs(&s, None, c), vec![0..2, 2..4, 4..6]);
        // a run closes when another follows it on its side
        assert_eq!(closed_lines(&s, None, false, c), 4);
        assert_eq!(closed_lines(&s[..3], None, false, c), 2);
        // the goodbyes cut the lines; the side before them closes
        assert_eq!(speech_runs(&s, Some(3), c), vec![0..2, 2..3, 3..6]);
        assert_eq!(closed_lines(&s[..4], Some(3), false, c), 3);
        assert_eq!(closed_lines(&s, Some(3), false, c), 3);
        assert_eq!(closed_lines(&s, Some(3), true, c), 6);
        // a line too long stands alone
        assert_eq!(speech_runs(&[2000, 10, 10], None, c), vec![0..1, 1..3]);
    }

    #[test]
    fn a_run_closes_at_four_lines_or_680_characters() {
        let c = SPEECH_RUN;
        // 13:14:5b: four short lines are a run, closed as soon as the fourth is said
        let s = [90; 10];
        assert_eq!(speech_runs(&s, None, c), vec![0..4, 4..8, 8..10]);
        assert_eq!(closed_lines(&s[..3], None, false, c), 0);
        assert_eq!(closed_lines(&s[..4], None, false, c), 4);
        assert_eq!(closed_lines(&s[..7], None, false, c), 4);
        assert_eq!(closed_lines(&s, None, false, c), 8);
        // long lines close on the characters first; a line over 680 stands alone
        assert_eq!(speech_runs(&[400, 300, 200, 700, 10], None, c), vec![0..1, 1..3, 3..4, 4..5]);
        assert_eq!(closed_lines(&[400, 300], None, false, c), 1);
        // the goodbyes still cut, and after the end every line is closed
        assert_eq!(speech_runs(&s, Some(6), c), vec![0..4, 4..6, 6..10]);
        assert_eq!(closed_lines(&s[..7], Some(6), false, c), 6);
        assert_eq!(closed_lines(&s[..9], None, true, c), 9);
    }

    #[test]
    fn the_server_and_the_worker_measure_a_line_alike() {
        assert_eq!(voiced_text("Hi!", "warm"), "[warmly] Hi!");
        assert_eq!(voiced_text(" [laughs] Hi! ", "warm"), "[laughs] Hi!");
        assert_eq!(voiced_text("Hi!", "deadpan"), "Hi!");
        assert_eq!(voiced_chars("Hi!", "curious"), "[curiously] Hi!".len());
    }
}
