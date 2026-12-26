//! Implements 13:14:10d, 5:4:21d, 13:4:2a, 13:14:8h: a prepared date folder as `render.build` reads it.
//! `transcript.json` (its turns, the names, the setting) says which `lines/NN.json` belong to the date (stale files
//! of an older, longer transcript are ignored, as `render.line_metas` does); a line with `lines/NN.wav` is voiced,
//! with its character times (`chars`, else from `words`) and its measured M, B and P moments; a captioned line has
//! no audio (13:4:2a). `load_line` reads one line, as the film worker does from the Python worker's prepared lines
//! (13:14:8h).

use crate::lipsync::{self, Pcm};
use crate::plan::{Line, Voice};
use anyhow::{Context, Result, anyhow};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub struct DateDir {
    pub dir: PathBuf,
    pub lines: Vec<Line>,
    /// Display names for captions, `[ada's, bram's]` (empty when the transcript has none).
    pub names: [String; 2],
    pub setting: Option<String>,
    pub captions: bool,
}

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

/// A line's stretch (5:4:21i): Python names it `"NN-MM"` (or `NN`), the film worker by its first line's number.
fn chunk(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_str()?.split('-').next()?.parse().ok())
}

/// Line `i` of the prepared folder `ld` (`NN.json`, and `NN.wav` when voiced); whether it is captioned.
pub fn load_line(ld: &Path, i: usize) -> Result<(Line, bool)> {
    let p = ld.join(format!("{i:02}.json"));
    let m: Value = serde_json::from_str(
        &std::fs::read_to_string(&p).with_context(|| format!("no {}", p.display()))?,
    )?;
    let captions = m["engine"].as_str() == Some("captions");
    let n = m["i"].as_u64().map_or(i, |v| v as usize);
    let wav = ld.join(format!("{n:02}.wav"));
    let voice = if wav.exists() {
        let pcm = Pcm::read(&wav)?;
        let chars: Vec<lipsync::CharTime> = match m["chars"].as_array() {
            Some(c) if !c.is_empty() => c
                .iter()
                .filter_map(|c| {
                    let ch = c[0].as_str()?.chars().next()?;
                    Some((ch, f(&c[1]), f(&c[2])))
                })
                .collect(),
            _ => {
                let words: Vec<(String, f64, f64)> = m["words"]
                    .as_array()
                    .map(|w| {
                        w.iter()
                            .filter_map(|w| Some((w[0].as_str()?.to_string(), f(&w[1]), f(&w[2]))))
                            .collect()
                    })
                    .unwrap_or_default();
                lipsync::chars_from_words(&words)
            }
        };
        let bilabials = m["bilabials"]
            .as_array()
            .map(|b| {
                b.iter()
                    .map(|v| if v.is_array() { f(&v[0]) } else { f(v) })
                    .collect()
            })
            .unwrap_or_default();
        Some(Voice {
            pcm,
            chars,
            bilabials,
        })
    } else {
        None
    };
    let line = Line {
        i: n,
        speaker: m["speaker"]
            .as_str()
            .ok_or_else(|| anyhow!("{}: no speaker", p.display()))?
            .to_string(),
        text: m["text"].as_str().unwrap_or("").to_string(),
        seconds: m["seconds"]
            .as_f64()
            .ok_or_else(|| anyhow!("{}: no seconds", p.display()))?,
        action: m["action"].as_str().unwrap_or("none").to_string(),
        chunk: chunk(&m["chunk"]),
        gap_before: m["gap_before"].as_f64(),
        voice,
    };
    Ok((line, captions))
}

impl DateDir {
    pub fn load(dir: &Path) -> Result<DateDir> {
        let ld = dir.join("lines");
        let tp = dir.join("transcript.json");
        let tj: Value = if tp.exists() {
            serde_json::from_str(&std::fs::read_to_string(&tp)?)
                .with_context(|| format!("{} is not JSON", tp.display()))?
        } else {
            Value::Null
        };
        let idx: Vec<usize> = match tj["turns"].as_array() {
            Some(t) => (0..t.len()).collect(),
            None => {
                let mut v: Vec<usize> = std::fs::read_dir(&ld)
                    .with_context(|| format!("no lines in {}", ld.display()))?
                    .filter_map(|e| {
                        let p = e.ok()?.path();
                        (p.extension()? == "json").then_some(())?;
                        p.file_stem()?.to_str()?.parse().ok()
                    })
                    .collect();
                v.sort();
                v
            }
        };
        let mut lines = vec![];
        let mut captions = false;
        for i in idx {
            let (line, c) = load_line(&ld, i)?;
            captions |= c;
            lines.push(line);
        }
        let name = |s: &str| tj["names"][s].as_str().unwrap_or("").to_string();
        Ok(DateDir {
            dir: dir.to_path_buf(),
            lines,
            names: [name("ada"), name("bram")],
            setting: tj["setting"].as_str().map(String::from),
            captions,
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn python_names_a_stretch_by_its_lines() {
        use serde_json::json;
        assert_eq!(super::chunk(&json!("03-07")), Some(3));
        assert_eq!(super::chunk(&json!("12")), Some(12));
        assert_eq!(super::chunk(&json!(5)), Some(5));
        assert_eq!(super::chunk(&json!(null)), None);
    }
}
