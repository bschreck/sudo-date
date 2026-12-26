// Implements 1:2:1a, 9:2:1a, 9:2:1b, 9:2:1c, 12:2:1c

mod exporter;
mod viewer;

use anyhow::{Context, Result, bail};
use dma_proto::{ReplayArchive, ShLightProbe};
use std::path::{Path, PathBuf};
use tracing_subscriber::EnvFilter;

pub const DEFAULT_SETTING_SLUG: &str = "sunset-rooftop-bistro";
pub const DEFAULT_DURATION_SECS: f32 = 10.0;

#[derive(Debug, Clone, PartialEq)]
pub struct CliArgs {
    pub setting: String,
    pub splat: Option<PathBuf>,
    pub replay: Option<PathBuf>,
    pub export_mp4: Option<PathBuf>,
    pub duration_secs: f32,
    pub show_help: bool,
}

impl Default for CliArgs {
    fn default() -> Self {
        Self {
            setting: DEFAULT_SETTING_SLUG.to_string(),
            splat: None,
            replay: None,
            export_mp4: None,
            duration_secs: DEFAULT_DURATION_SECS,
            show_help: false,
        }
    }
}

pub fn parse_args<I, S>(args: I) -> Result<CliArgs>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut parsed = CliArgs::default();
    let mut iter = args.into_iter().map(Into::into);
    // Skip executable path (argv[0]).
    let _program = iter.next();

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                parsed.show_help = true;
                return Ok(parsed);
            }
            "--setting" => {
                let val = next_value(&mut iter, "--setting")?;
                if val.trim().is_empty() {
                    bail!("--setting requires a non-empty slug");
                }
                parsed.setting = val;
            }
            "--splat" => {
                let val = next_value(&mut iter, "--splat")?;
                parsed.splat = Some(PathBuf::from(val));
            }
            "--replay" => {
                let val = next_value(&mut iter, "--replay")?;
                parsed.replay = Some(PathBuf::from(val));
            }
            "--export-mp4" => {
                let val = next_value(&mut iter, "--export-mp4")?;
                parsed.export_mp4 = Some(PathBuf::from(val));
            }
            "--duration-secs" => {
                let val = next_value(&mut iter, "--duration-secs")?;
                let secs: f32 = val
                    .parse()
                    .with_context(|| format!("invalid --duration-secs value '{val}'"))?;
                if !secs.is_finite() || secs <= 0.0 {
                    bail!("--duration-secs must be a positive finite number (got {secs})");
                }
                parsed.duration_secs = secs;
            }
            other => {
                bail!("unknown CLI argument '{other}'. Run with --help for usage.");
            }
        }
    }

    Ok(parsed)
}

fn next_value(iter: &mut impl Iterator<Item = String>, flag: &str) -> Result<String> {
    iter.next()
        .with_context(|| format!("{flag} requires a value"))
}

fn print_usage() {
    println!(
        "sudo.date — Native Desktop Viewer & Exporter\n\
         \n\
         USAGE:\n\
           dma-desktop [OPTIONS]\n\
         \n\
         OPTIONS:\n\
           --setting <slug>          Venue slug (default: {DEFAULT_SETTING_SLUG})\n\
           --splat <path>            Path to .spz, .ply, or .splat Gaussian cloud\n\
           --replay <path>           Path to postcard-encoded replay.bin archive\n\
           --export-mp4 <output.mp4> Render headless frames and encode local MP4\n\
           --duration-secs <f32>     Preview loop or export duration in seconds (default: {DEFAULT_DURATION_SECS})\n\
           -h, --help                Print this help message"
    );
}

pub fn load_splat_cloud(
    setting_slug: &str,
    splat_path: Option<&Path>,
) -> Result<dma_render::GaussianCloud> {
    match splat_path {
        Some(path) => {
            let bytes = std::fs::read(path)
                .with_context(|| format!("failed to read splat file {}", path.display()))?;
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .unwrap_or_default();
            match ext.as_str() {
                "spz" => dma_render::GaussianCloud::parse_spz(&bytes)
                    .map_err(|e| anyhow::anyhow!("failed to parse .spz {}: {e}", path.display())),
                "ply" => dma_render::GaussianCloud::parse_ply(&bytes)
                    .map_err(|e| anyhow::anyhow!("failed to parse .ply {}: {e}", path.display())),
                "splat" => dma_render::GaussianCloud::parse_splat(&bytes)
                    .map_err(|e| anyhow::anyhow!("failed to parse .splat {}: {e}", path.display())),
                _ => bail!(
                    "unsupported splat file extension '.{ext}' for {} (expected .spz, .ply, or .splat)",
                    path.display()
                ),
            }
        }
        None => Ok(dma_render::GaussianCloud::synthetic_venue_fixture(
            setting_slug,
        )),
    }
}

pub fn load_replay_archive(path: &Path) -> Result<ReplayArchive> {
    let bytes = std::fs::read(path)
        .with_context(|| format!("failed to read replay archive {}", path.display()))?;
    if let Ok(player) = dma_sim::ReplayPlayer::from_bytes(&bytes) {
        return Ok(player.archive().clone());
    }
    postcard::from_bytes::<ReplayArchive>(&bytes)
        .with_context(|| format!("failed to decode postcard ReplayArchive from {}", path.display()))
}

pub fn resolve_light_probe(setting_slug: &str, replay: Option<&ReplayArchive>) -> ShLightProbe {
    replay
        .map(|r| r.manifest.sh_light_probe.clone())
        .unwrap_or_else(|| dma_render::GaussianCloud::venue_light_probe(setting_slug))
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

fn main() -> Result<()> {
    init_tracing();

    let args = parse_args(std::env::args())?;
    if args.show_help {
        print_usage();
        return Ok(());
    }

    let replay = args
        .replay
        .as_deref()
        .map(load_replay_archive)
        .transpose()?;

    let setting_slug = replay
        .as_ref()
        .map(|r| r.header.setting_slug.as_str())
        .unwrap_or(args.setting.as_str())
        .to_string();

    let cloud = load_splat_cloud(&setting_slug, args.splat.as_deref())?;
    let light_probe = resolve_light_probe(&setting_slug, replay.as_ref());

    if let Some(output_mp4) = args.export_mp4.as_deref() {
        exporter::export_mp4(
            output_mp4,
            &setting_slug,
            cloud,
            light_probe,
            replay.as_ref(),
            args.duration_secs,
        )
    } else {
        viewer::run_viewer(
            setting_slug,
            cloud,
            light_probe,
            replay,
            args.duration_secs,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parses_defaults() {
        let parsed = parse_args(["dma-desktop"]).expect("defaults should parse");
        assert_eq!(parsed.setting, DEFAULT_SETTING_SLUG);
        assert_eq!(parsed.splat, None);
        assert_eq!(parsed.replay, None);
        assert_eq!(parsed.export_mp4, None);
        assert!((parsed.duration_secs - 10.0).abs() < f32::EPSILON);
        assert!(!parsed.show_help);
    }

    #[test]
    fn cli_parses_all_flags() {
        let parsed = parse_args([
            "dma-desktop",
            "--setting",
            "moonlit-jazz-lounge",
            "--splat",
            "/tmp/venue.spz",
            "--replay",
            "/tmp/replay.bin",
            "--export-mp4",
            "/tmp/out.mp4",
            "--duration-secs",
            "24.5",
        ])
        .expect("all flags should parse");

        assert_eq!(parsed.setting, "moonlit-jazz-lounge");
        assert_eq!(parsed.splat, Some(PathBuf::from("/tmp/venue.spz")));
        assert_eq!(parsed.replay, Some(PathBuf::from("/tmp/replay.bin")));
        assert_eq!(parsed.export_mp4, Some(PathBuf::from("/tmp/out.mp4")));
        assert!((parsed.duration_secs - 24.5).abs() < f32::EPSILON);
        assert!(!parsed.show_help);
    }

    #[test]
    fn cli_parses_help_flag() {
        let parsed = parse_args(["dma-desktop", "--help"]).expect("--help should parse");
        assert!(parsed.show_help);
    }

    #[test]
    fn cli_rejects_invalid_inputs() {
        assert!(parse_args(["dma-desktop", "--setting"]).is_err());
        assert!(parse_args(["dma-desktop", "--setting", "  "]).is_err());
        assert!(parse_args(["dma-desktop", "--duration-secs", "0"]).is_err());
        assert!(parse_args(["dma-desktop", "--duration-secs", "-3.5"]).is_err());
        assert!(parse_args(["dma-desktop", "--duration-secs", "abc"]).is_err());
        assert!(parse_args(["dma-desktop", "--unknown-flag"]).is_err());
    }
}
