// Implements 9:2:1a, 9:2:1c, 12:2:1c

use crate::viewer::{ReplayPlayback, sample_scene_avatars};
use anyhow::{Context, Result, bail};
use dma_domain::CameraMode;
use dma_proto::{ReplayArchive, ShLightProbe};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

pub const EXPORT_WIDTH: u32 = 1280;
pub const EXPORT_HEIGHT: u32 = 720;
pub const EXPORT_FPS: u32 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoEncoder {
    H264VideoToolbox,
    H264Nvenc,
    H264Vaapi,
    Libx264,
}

impl VideoEncoder {
    #[must_use]
    pub const fn ffmpeg_name(self) -> &'static str {
        match self {
            Self::H264VideoToolbox => "h264_videotoolbox",
            Self::H264Nvenc => "h264_nvenc",
            Self::H264Vaapi => "h264_vaapi",
            Self::Libx264 => "libx264",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RawSequenceMetadata {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub pixel_format: &'static str,
    pub frame_count: u32,
    pub duration_secs: f32,
}

impl RawSequenceMetadata {
    #[must_use]
    pub fn to_json_value(&self) -> serde_json::Value {
        serde_json::json!({
            "width": self.width,
            "height": self.height,
            "fps": self.fps,
            "pixel_format": self.pixel_format,
            "frame_count": self.frame_count,
            "duration_secs": self.duration_secs,
        })
    }
}

#[must_use]
pub fn platform_encoder_preference() -> &'static [VideoEncoder] {
    #[cfg(target_os = "macos")]
    {
        &[VideoEncoder::H264VideoToolbox, VideoEncoder::Libx264]
    }
    #[cfg(target_os = "linux")]
    {
        &[
            VideoEncoder::H264Nvenc,
            VideoEncoder::H264Vaapi,
            VideoEncoder::Libx264,
        ]
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        &[VideoEncoder::H264Nvenc, VideoEncoder::Libx264]
    }
}

#[must_use]
pub fn select_encoder_from_list(
    encoders_output: &str,
    preference: &[VideoEncoder],
) -> Option<VideoEncoder> {
    preference
        .iter()
        .copied()
        .find(|enc| encoders_output.contains(enc.ffmpeg_name()))
}

fn detect_ffmpeg_encoder() -> Option<VideoEncoder> {
    let output = Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    select_encoder_from_list(&stdout, platform_encoder_preference())
}

fn build_ffmpeg_args(
    encoder: VideoEncoder,
    width: u32,
    height: u32,
    fps: u32,
    output_path: &Path,
) -> Vec<String> {
    let mut args = vec![
        "-y".to_string(),
        "-f".to_string(),
        "rawvideo".to_string(),
        "-pixel_format".to_string(),
        "rgba".to_string(),
        "-video_size".to_string(),
        format!("{width}x{height}"),
        "-framerate".to_string(),
        fps.to_string(),
        "-i".to_string(),
        "-".to_string(),
    ];

    match encoder {
        VideoEncoder::H264VideoToolbox => {
            args.extend([
                "-c:v".to_string(),
                "h264_videotoolbox".to_string(),
                "-b:v".to_string(),
                "8M".to_string(),
                "-pix_fmt".to_string(),
                "yuv420p".to_string(),
            ]);
        }
        VideoEncoder::H264Nvenc => {
            args.extend([
                "-c:v".to_string(),
                "h264_nvenc".to_string(),
                "-preset".to_string(),
                "p4".to_string(),
                "-cq".to_string(),
                "20".to_string(),
                "-pix_fmt".to_string(),
                "yuv420p".to_string(),
            ]);
        }
        VideoEncoder::H264Vaapi => {
            args.extend([
                "-vaapi_device".to_string(),
                "/dev/dri/renderD128".to_string(),
                "-vf".to_string(),
                "format=nv12,hwupload".to_string(),
                "-c:v".to_string(),
                "h264_vaapi".to_string(),
                "-qp".to_string(),
                "20".to_string(),
            ]);
        }
        VideoEncoder::Libx264 => {
            args.extend([
                "-c:v".to_string(),
                "libx264".to_string(),
                "-preset".to_string(),
                "medium".to_string(),
                "-crf".to_string(),
                "18".to_string(),
                "-pix_fmt".to_string(),
                "yuv420p".to_string(),
            ]);
        }
    }

    args.extend([
        "-movflags".to_string(),
        "+faststart".to_string(),
        output_path.to_string_lossy().into_owned(),
    ]);
    args
}

fn spawn_ffmpeg(
    encoder: VideoEncoder,
    width: u32,
    height: u32,
    fps: u32,
    output_path: &Path,
) -> Result<Child> {
    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).with_context(|| {
                format!("failed to create export directory {}", parent.display())
            })?;
        }
    }

    let args = build_ffmpeg_args(encoder, width, height, fps, output_path);
    Command::new("ffmpeg")
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("failed to spawn ffmpeg with encoder {}", encoder.ffmpeg_name()))
}

pub struct RawRgbaSequenceWriter {
    dir: PathBuf,
    width: u32,
    height: u32,
    fps: u32,
    duration_secs: f32,
    written_frames: u32,
}

impl RawRgbaSequenceWriter {
    pub fn create_for_mp4_path(
        output_mp4: &Path,
        width: u32,
        height: u32,
        fps: u32,
        duration_secs: f32,
    ) -> Result<Self> {
        let stem = output_mp4
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("date_export");
        let parent = output_mp4
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let dir = parent.join(format!("{stem}_rgba"));
        Self::create_in_dir(dir, width, height, fps, duration_secs)
    }

    pub fn create_in_dir(
        dir: PathBuf,
        width: u32,
        height: u32,
        fps: u32,
        duration_secs: f32,
    ) -> Result<Self> {
        std::fs::create_dir_all(&dir).with_context(|| {
            format!(
                "failed to create raw RGBA fallback directory {}",
                dir.display()
            )
        })?;
        Ok(Self {
            dir,
            width,
            height,
            fps,
            duration_secs,
            written_frames: 0,
        })
    }

    pub fn write_frame(&mut self, frame_index: u32, rgba: &[u8]) -> Result<()> {
        let expected_len = (self.width as usize) * (self.height as usize) * 4;
        if rgba.len() != expected_len {
            bail!(
                "frame {frame_index} byte size mismatch: expected {expected_len}, got {}",
                rgba.len()
            );
        }
        let path = self.dir.join(format!("frame_{frame_index:06}.rgba"));
        let mut writer = BufWriter::new(File::create(&path)?);
        writer.write_all(rgba)?;
        writer.flush()?;
        self.written_frames += 1;
        Ok(())
    }

    pub fn finish(self) -> Result<PathBuf> {
        let meta = RawSequenceMetadata {
            width: self.width,
            height: self.height,
            fps: self.fps,
            pixel_format: "rgba8",
            frame_count: self.written_frames,
            duration_secs: self.duration_secs,
        };
        let meta_path = self.dir.join("metadata.json");
        let json = serde_json::to_vec_pretty(&meta.to_json_value())?;
        std::fs::write(&meta_path, json)?;
        Ok(self.dir)
    }
}

pub fn export_mp4(
    output_mp4: &Path,
    setting_slug: &str,
    cloud: dma_render::GaussianCloud,
    light_probe: ShLightProbe,
    replay: Option<&ReplayArchive>,
    duration_secs: f32,
) -> Result<()> {
    let playback = replay.map(ReplayPlayback::from_archive);
    let total_duration = playback
        .as_ref()
        .map(|p| duration_secs.min(p.total_duration_secs()).max(0.5))
        .unwrap_or(duration_secs)
        .max(0.5);

    let total_frames = ((total_duration * (EXPORT_FPS as f32)).round() as u32).max(1);
    let dt_secs = 1.0_f32 / (EXPORT_FPS as f32);

    let mut renderer = dma_render::HybridRenderer::new_headless(
        EXPORT_WIDTH,
        EXPORT_HEIGHT,
    )
    .context("failed to initialize headless HybridRenderer")?;

    renderer.set_splat_cloud(cloud);
    renderer.set_scene_props(dma_render::RenderSceneProp::venue_props(setting_slug));
    renderer.set_light_probe(light_probe);
    renderer.set_camera_mode(CameraMode::DirectorAuto);

    let expected_frame_bytes = (EXPORT_WIDTH as usize) * (EXPORT_HEIGHT as usize) * 4;

    if let Some(encoder) = detect_ffmpeg_encoder() {
        tracing::info!(
            encoder = encoder.ffmpeg_name(),
            frames = total_frames,
            output = %output_mp4.display(),
            "exporting MP4 via local ffmpeg hardware/software encoder"
        );
        let mut child = spawn_ffmpeg(encoder, EXPORT_WIDTH, EXPORT_HEIGHT, EXPORT_FPS, output_mp4)?;
        let mut stdin = child
            .stdin
            .take()
            .context("ffmpeg stdin pipe unavailable")?;

        for frame_idx in 0..total_frames {
            let time_secs = (frame_idx as f32) * dt_secs;
            let avatars = sample_scene_avatars(playback.as_ref(), setting_slug, time_secs);
            let rgba = renderer
                .render_offscreen_rgba(&avatars, dt_secs, time_secs)
                .with_context(|| format!("offscreen render failed on frame {frame_idx}"))?;
            if rgba.len() != expected_frame_bytes {
                bail!(
                    "offscreen frame {frame_idx} returned {} bytes (expected {expected_frame_bytes})",
                    rgba.len()
                );
            }
            stdin.write_all(&rgba).with_context(|| {
                format!("failed writing frame {frame_idx} to ffmpeg stdin")
            })?;
        }

        stdin.flush()?;
        drop(stdin);

        let output = child.wait_with_output()?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!(
                "ffmpeg exited with status {}: {stderr}",
                output.status
            );
        }

        tracing::info!(output = %output_mp4.display(), "MP4 export completed");
        return Ok(());
    }

    tracing::warn!(
        output = %output_mp4.display(),
        "ffmpeg not available on PATH; writing raw .rgba frame sequence fallback"
    );

    let mut seq = RawRgbaSequenceWriter::create_for_mp4_path(
        output_mp4,
        EXPORT_WIDTH,
        EXPORT_HEIGHT,
        EXPORT_FPS,
        total_duration,
    )?;

    for frame_idx in 0..total_frames {
        let time_secs = (frame_idx as f32) * dt_secs;
        let avatars = sample_scene_avatars(playback.as_ref(), setting_slug, time_secs);
        let rgba = renderer
            .render_offscreen_rgba(&avatars, dt_secs, time_secs)
            .with_context(|| format!("offscreen render failed on frame {frame_idx}"))?;
        seq.write_frame(frame_idx, &rgba)?;
    }

    let out_dir = seq.finish()?;
    tracing::info!(dir = %out_dir.display(), "raw .rgba frame sequence export completed");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoder_selection_prefers_hardware_encoders() {
        let mac_list = " V....D libx264\n V....D h264_videotoolbox\n";
        assert_eq!(
            select_encoder_from_list(
                mac_list,
                &[VideoEncoder::H264VideoToolbox, VideoEncoder::Libx264]
            ),
            Some(VideoEncoder::H264VideoToolbox)
        );

        let linux_list = " V....D libx264\n V....D h264_vaapi\n V....D h264_nvenc\n";
        assert_eq!(
            select_encoder_from_list(
                linux_list,
                &[
                    VideoEncoder::H264Nvenc,
                    VideoEncoder::H264Vaapi,
                    VideoEncoder::Libx264
                ]
            ),
            Some(VideoEncoder::H264Nvenc)
        );

        let cpu_only = " V....D libx264\n";
        assert_eq!(
            select_encoder_from_list(
                cpu_only,
                &[VideoEncoder::H264VideoToolbox, VideoEncoder::Libx264]
            ),
            Some(VideoEncoder::Libx264)
        );
    }

    #[test]
    fn raw_rgba_fallback_writes_frames_and_metadata() {
        let temp_dir = std::env::temp_dir().join(format!(
            "dma_desktop_rgba_test_{}",
            dma_domain::DateId::new()
        ));
        let mut writer = RawRgbaSequenceWriter::create_in_dir(temp_dir.clone(), 4, 2, 30, 0.1)
            .expect("create fallback dir");

        let frame = vec![255_u8; 4 * 2 * 4];
        writer.write_frame(0, &frame).expect("write frame 0");
        writer.write_frame(1, &frame).expect("write frame 1");

        // Reject wrong buffer sizes.
        assert!(writer.write_frame(2, &[0_u8; 4]).is_err());

        let finished_dir = writer.finish().expect("finish sequence");
        assert!(finished_dir.join("frame_000000.rgba").is_file());
        assert!(finished_dir.join("frame_000001.rgba").is_file());
        let meta_raw = std::fs::read_to_string(finished_dir.join("metadata.json"))
            .expect("read metadata.json");
        assert!(meta_raw.contains("\"frame_count\": 2"));
        assert!(meta_raw.contains("\"pixel_format\": \"rgba8\""));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
