// Implements 1:1:3, 1:1:4, 12:3:1a, 13:20:1b

use regex::Regex;
use std::path::Path;
use std::sync::OnceLock;

const BANNED_TOP_LEVEL_KEYWORDS: &[&str] = &[
    "rust",
    "cargo",
    "wasm",
    "webassembly",
    "leptos",
    "axum",
    "wgpu",
    "wgsl",
    "postgresql",
    "pgvector",
    "gcp",
    "cloud run",
    "cloud sql",
    "gcs",
    "stripe",
    "elevenlabs",
    "tripo3d",
    "meshy",
    "tokio",
    "sqlx",
    "postcard",
    "webgpu",
    "webgl2",
    "webcodecs",
    "metal",
    "vulkan",
    "directx",
];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct CoordKey {
    book: u32,
    chapter: u32,
    verse: u32,
    is_sub: u8,
    sub_letter: String,
}

fn heading_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^#{1,3}\s+(\d+):(\d+):(\d+)\s+").expect("valid heading regex"))
}

fn verse_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^- (?:\*\*)?(\d+):(\d+):(\d+)(?:\*\*)?\s+(.+)$").expect("valid verse regex")
    })
}

fn sub_verse_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^  - (?:\*\*)?(\d+):(\d+):(\d+)([a-z]+)(?:\*\*)?\s+(.+)$")
            .expect("valid sub-verse regex")
    })
}

/// Validates `Bible.md` formatting, monotonic coordinate ordering, and stack-agnostic top-level verses.
pub fn lint_bible_markdown(content: &str) -> Result<usize, Vec<String>> {
    let mut errors = Vec::new();
    let mut prev_coord: Option<CoordKey> = None;
    let mut verse_count = 0usize;

    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.trim_end();
        if line.is_empty() {
            continue;
        }

        if let Some(caps) = heading_re().captures(line) {
            let key = CoordKey {
                book: caps[1].parse().unwrap_or(0),
                chapter: caps[2].parse().unwrap_or(0),
                verse: caps[3].parse().unwrap_or(0),
                is_sub: 0,
                sub_letter: String::new(),
            };
            if let Some(prev) = &prev_coord
                && &key < prev {
                    errors.push(format!("line {line_no}: heading coordinate regressed out of order"));
                }
            prev_coord = Some(key);
            continue;
        }

        if let Some(caps) = verse_re().captures(line) {
            let key = CoordKey {
                book: caps[1].parse().unwrap_or(0),
                chapter: caps[2].parse().unwrap_or(0),
                verse: caps[3].parse().unwrap_or(0),
                is_sub: 0,
                sub_letter: String::new(),
            };
            if let Some(prev) = &prev_coord
                && &key <= prev {
                    errors.push(format!("line {line_no}: top-level verse coordinate did not advance"));
                }
            let body = caps[4].to_ascii_lowercase();
            for kw in BANNED_TOP_LEVEL_KEYWORDS {
                let pattern = format!(r"\b{}\b", regex::escape(kw));
                let kw_re = Regex::new(&pattern).expect("valid keyword regex");
                if kw_re.is_match(&body) {
                    errors.push(format!(
                        "line {line_no}: banned stack-specific keyword `{kw}` in top-level verse"
                    ));
                }
            }
            prev_coord = Some(key);
            verse_count += 1;
            continue;
        }

        if let Some(caps) = sub_verse_re().captures(line) {
            let key = CoordKey {
                book: caps[1].parse().unwrap_or(0),
                chapter: caps[2].parse().unwrap_or(0),
                verse: caps[3].parse().unwrap_or(0),
                is_sub: 1,
                sub_letter: caps[4].to_string(),
            };
            if let Some(prev) = &prev_coord
                && &key <= prev {
                    errors.push(format!("line {line_no}: sub-verse coordinate regressed out of order"));
                }
            prev_coord = Some(key);
            verse_count += 1;
            continue;
        }

        errors.push(format!(
            "line {line_no}: invalid Bible.md line format (expected heading, `- B:C:V`, or `  - B:C:Va`)"
        ));
    }

    if errors.is_empty() {
        Ok(verse_count)
    } else {
        Err(errors)
    }
}

pub fn lint_bible_file(path: &Path) -> Result<usize, Vec<String>> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| vec![format!("failed to read {}: {e}", path.display())])?;
    lint_bible_markdown(&text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn bible_lint() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let bible_path = manifest_dir.join("../../Bible.md");
        // 13:20:1b: the public copy ships without the Bible; it is required wherever AGENTS.md requires one.
        let agents = std::fs::read_to_string(manifest_dir.join("../../AGENTS.md")).unwrap_or_default();
        if !bible_path.exists() && !agents.contains("Bible.md") {
            return;
        }
        let res = lint_bible_file(&bible_path);
        match res {
            Ok(count) => assert!(count >= 50, "expected full Bible.md verses, got {count}"),
            Err(errs) => panic!("Bible.md lint failed:\n{}", errs.join("\n")),
        }
    }

    #[test]
    fn bible_lint_rejects_banned_keyword_in_top_level_verse() {
        let bad = "# 1:0:0 Book\n- **1:1:1** Uses Rust and PostgreSQL directly.\n";
        let errs = lint_bible_markdown(bad).unwrap_err();
        assert!(errs.len() >= 2);
    }
}
