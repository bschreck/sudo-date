// Implements 9:2:1c, 9:2:1d, 13:7:5e

use js_sys::{Array, Function, Object, Reflect, Uint8Array};
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{Blob, BlobPropertyBag, HtmlAnchorElement, HtmlCanvasElement, Url};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebCodecsCapabilities {
    pub video_encoder: bool,
    pub audio_encoder: bool,
    pub video_frame: bool,
    pub offscreen_canvas: bool,
}

impl WebCodecsCapabilities {
    #[must_use]
    pub fn detect() -> Self {
        let Some(window) = web_sys::window() else {
            return Self {
                video_encoder: false,
                audio_encoder: false,
                video_frame: false,
                offscreen_canvas: false,
            };
        };
        let global: JsValue = window.into();
        let has = |name: &str| Reflect::has(&global, &JsValue::from_str(name)).unwrap_or(false);
        Self {
            video_encoder: has("VideoEncoder"),
            audio_encoder: has("AudioEncoder"),
            video_frame: has("VideoFrame"),
            offscreen_canvas: has("OffscreenCanvas"),
        }
    }

    #[must_use]
    pub fn supports_local_webcodecs_export(&self) -> bool {
        self.video_encoder && self.video_frame
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExportStatus {
    pub active: bool,
    pub encoded_frames: u32,
    pub total_frames: u32,
    pub message: String,
}

/// Captures frames from the active `<canvas>` using browser `WebCodecs` (`VideoEncoder`),
/// packages a playable WebM container locally on user hardware, triggers a browser file download,
/// and returns the encoded bytes for optional private cloud upload (`9:2:1d`).
pub async fn export_canvas_webm(
    canvas: HtmlCanvasElement,
    filename: &str,
    fps: u32,
    duration_secs: f32,
    on_progress: impl Fn(ExportStatus) + 'static,
) -> Result<Vec<u8>, String> {
    let caps = WebCodecsCapabilities::detect();
    if !caps.supports_local_webcodecs_export() {
        return Err(
            "Video export needs a newer browser (Chrome, Edge, or Safari 16.4+) — or you can use the desktop app."
                .to_string(),
        );
    }

    let width = canvas.width().max(640);
    let height = canvas.height().max(360);
    let fps = fps.clamp(15, 60);
    let total_frames = ((duration_secs.clamp(1.0, 120.0)) * (fps as f32)).round() as u32;

    on_progress(ExportStatus {
        active: true,
        encoded_frames: 0,
        total_frames,
        message: "Getting your video ready…".to_string(),
    });

    let global: JsValue = web_sys::window()
        .ok_or_else(|| "Missing browser window".to_string())?
        .into();

    let encoded_chunks: Rc<RefCell<Vec<(u64, bool, Vec<u8>)>>> = Rc::new(RefCell::new(Vec::new()));
    let chunks_out = Rc::clone(&encoded_chunks);

    let output_cb = Closure::wrap(Box::new(move |chunk: JsValue, _meta: JsValue| {
        let byte_length = Reflect::get(&chunk, &JsValue::from_str("byteLength"))
            .ok()
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0) as usize;
        let timestamp_us = Reflect::get(&chunk, &JsValue::from_str("timestamp"))
            .ok()
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0) as u64;
        let chunk_type = Reflect::get(&chunk, &JsValue::from_str("type"))
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_default();
        let is_key = chunk_type == "key";

        if byte_length > 0 {
            let buf = Uint8Array::new_with_length(byte_length as u32);
            if let Ok(copy_to) = Reflect::get(&chunk, &JsValue::from_str("copyTo")) {
                if let Ok(func) = copy_to.dyn_into::<Function>() {
                    let _ = func.call1(&chunk, &buf);
                    let mut out = vec![0u8; byte_length];
                    buf.copy_to(&mut out);
                    chunks_out.borrow_mut().push((timestamp_us, is_key, out));
                }
            }
        }
    }) as Box<dyn FnMut(JsValue, JsValue)>);

    let error_cb = Closure::wrap(Box::new(move |err: JsValue| {
        web_sys::console::error_1(&err);
    }) as Box<dyn FnMut(JsValue)>);

    let init_obj = Object::new();
    Reflect::set(&init_obj, &JsValue::from_str("output"), output_cb.as_ref())
        .map_err(|e| format!("{e:?}"))?;
    Reflect::set(&init_obj, &JsValue::from_str("error"), error_cb.as_ref())
        .map_err(|e| format!("{e:?}"))?;

    let video_encoder_ctor: Function = Reflect::get(&global, &JsValue::from_str("VideoEncoder"))
        .map_err(|e| format!("VideoEncoder lookup failed: {e:?}"))?
        .dyn_into()
        .map_err(|_| "VideoEncoder is not a constructor".to_string())?;

    let encoder = Reflect::construct(&video_encoder_ctor, &Array::of1(&init_obj))
        .map_err(|e| format!("VideoEncoder construct failed: {e:?}"))?;

    let config = Object::new();
    Reflect::set(&config, &JsValue::from_str("codec"), &JsValue::from_str("vp8"))
        .map_err(|e| format!("{e:?}"))?;
    Reflect::set(&config, &JsValue::from_str("width"), &JsValue::from_f64(f64::from(width)))
        .map_err(|e| format!("{e:?}"))?;
    Reflect::set(&config, &JsValue::from_str("height"), &JsValue::from_f64(f64::from(height)))
        .map_err(|e| format!("{e:?}"))?;
    Reflect::set(&config, &JsValue::from_str("bitrate"), &JsValue::from_f64(2_500_000.0))
        .map_err(|e| format!("{e:?}"))?;
    Reflect::set(&config, &JsValue::from_str("framerate"), &JsValue::from_f64(f64::from(fps)))
        .map_err(|e| format!("{e:?}"))?;

    let configure_fn: Function = Reflect::get(&encoder, &JsValue::from_str("configure"))
        .map_err(|e| format!("configure lookup failed: {e:?}"))?
        .dyn_into()
        .map_err(|_| "configure is not a function".to_string())?;
    configure_fn
        .call1(&encoder, &config)
        .map_err(|e| format!("VideoEncoder.configure failed: {e:?}"))?;

    let video_frame_ctor: Function = Reflect::get(&global, &JsValue::from_str("VideoFrame"))
        .map_err(|e| format!("VideoFrame lookup failed: {e:?}"))?
        .dyn_into()
        .map_err(|_| "VideoFrame is not a constructor".to_string())?;
    let encode_fn: Function = Reflect::get(&encoder, &JsValue::from_str("encode"))
        .map_err(|e| format!("encode lookup failed: {e:?}"))?
        .dyn_into()
        .map_err(|_| "encode is not a function".to_string())?;

    let frame_step_us = 1_000_000u64 / u64::from(fps);
    let frame_delay_ms = (1000 / fps).max(16);

    for idx in 0..total_frames {
        let timestamp_us = u64::from(idx) * frame_step_us;
        let vf_opts = Object::new();
        Reflect::set(
            &vf_opts,
            &JsValue::from_str("timestamp"),
            &JsValue::from_f64(timestamp_us as f64),
        )
        .map_err(|e| format!("{e:?}"))?;

        let frame = Reflect::construct(&video_frame_ctor, &Array::of2(&canvas, &vf_opts))
            .map_err(|e| format!("VideoFrame construct failed: {e:?}"))?;

        let encode_opts = Object::new();
        Reflect::set(
            &encode_opts,
            &JsValue::from_str("keyFrame"),
            &JsValue::from_bool(idx % fps == 0),
        )
        .ok();
        encode_fn
            .call2(&encoder, &frame, &encode_opts)
            .map_err(|e| format!("VideoEncoder.encode failed: {e:?}"))?;

        if let Ok(close_fn) = Reflect::get(&frame, &JsValue::from_str("close")) {
            if let Ok(func) = close_fn.dyn_into::<Function>() {
                let _ = func.call0(&frame);
            }
        }

        if idx % 5 == 0 || idx + 1 == total_frames {
            on_progress(ExportStatus {
                active: true,
                encoded_frames: idx + 1,
                total_frames,
                message: format!("Recording video ({}%)…", (idx + 1) * 100 / total_frames.max(1)),
            });
        }
        gloo_timers::future::TimeoutFuture::new(frame_delay_ms).await;
    }

    if let Ok(flush_fn) = Reflect::get(&encoder, &JsValue::from_str("flush")) {
        if let Ok(func) = flush_fn.dyn_into::<Function>() {
            let promise = func
                .call0(&encoder)
                .map_err(|e| format!("VideoEncoder.flush failed: {e:?}"))?;
            let _ = JsFuture::from(js_sys::Promise::from(promise)).await;
        }
    }
    if let Ok(close_fn) = Reflect::get(&encoder, &JsValue::from_str("close")) {
        if let Ok(func) = close_fn.dyn_into::<Function>() {
            let _ = func.call0(&encoder);
        }
    }

    drop(output_cb);
    drop(error_cb);

    let chunks = encoded_chunks.borrow();
    if chunks.is_empty() {
        return Err("WebCodecs produced zero encoded frames".to_string());
    }
    let webm_bytes = mux_vp8_webm(width as u16, height as u16, &chunks);
    trigger_browser_download(&webm_bytes, filename, "video/webm")?;

    on_progress(ExportStatus {
        active: false,
        encoded_frames: total_frames,
        total_frames,
        message: format!(
            "Video downloaded! ({:.1} KB)",
            (webm_bytes.len() as f64) / 1024.0
        ),
    });

    Ok(webm_bytes)
}

/// Triggers an immediate client-side file download from an in-memory byte slice.
pub fn trigger_browser_download(bytes: &[u8], filename: &str, mime_type: &str) -> Result<(), String> {
    let window = web_sys::window().ok_or_else(|| "No browser window".to_string())?;
    let document = window
        .document()
        .ok_or_else(|| "No document available".to_string())?;

    let uint8 = Uint8Array::from(bytes);
    let parts = Array::of1(&uint8);
    let props = BlobPropertyBag::new();
    props.set_type(mime_type);
    let blob = Blob::new_with_u8_array_sequence_and_options(&parts, &props)
        .map_err(|e| format!("Blob creation failed: {e:?}"))?;
    let url = Url::create_object_url_with_blob(&blob)
        .map_err(|e| format!("Object URL failed: {e:?}"))?;

    let anchor: HtmlAnchorElement = document
        .create_element("a")
        .map_err(|e| format!("Anchor creation failed: {e:?}"))?
        .dyn_into()
        .map_err(|_| "Element was not HtmlAnchorElement".to_string())?;
    anchor.set_href(&url);
    anchor.set_download(filename);
    anchor.click();
    let _ = Url::revoke_object_url(&url);
    Ok(())
}

/// Minimal EBML/Matroska WebM muxer wrapping VP8 `EncodedVideoChunk` payloads.
#[must_use]
pub fn mux_vp8_webm(width: u16, height: u16, chunks: &[(u64, bool, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    // EBML Header
    let mut ebml_body = Vec::new();
    write_uint_el(&mut ebml_body, 0x4286, 1); // EBMLVersion
    write_uint_el(&mut ebml_body, 0x42F7, 1); // EBMLReadVersion
    write_uint_el(&mut ebml_body, 0x42F2, 4); // EBMLMaxIDLength
    write_uint_el(&mut ebml_body, 0x42F3, 8); // EBMLMaxSizeLength
    write_str_el(&mut ebml_body, 0x4282, "webm"); // DocType
    write_uint_el(&mut ebml_body, 0x4287, 4); // DocTypeVersion
    write_uint_el(&mut ebml_body, 0x4285, 2); // DocTypeReadVersion
    write_master(&mut out, 0x1A45_DFA3, &ebml_body);

    // Segment payload
    let mut segment_body = Vec::new();

    // Info
    let mut info_body = Vec::new();
    write_uint_el(&mut info_body, 0x2AD7B1, 1_000_000); // TimecodeScale = 1ms
    write_str_el(&mut info_body, 0x4D80, "sudo.date-WebCodecs");
    write_str_el(&mut info_body, 0x5741, "sudo.date");
    write_master(&mut segment_body, 0x1549_A966, &info_body);

    // Tracks (Video track 1 = V_VP8)
    let mut video_el = Vec::new();
    write_uint_el(&mut video_el, 0xB0, u64::from(width));
    write_uint_el(&mut video_el, 0xBA, u64::from(height));

    let mut track_entry = Vec::new();
    write_uint_el(&mut track_entry, 0xD7, 1); // TrackNumber
    write_uint_el(&mut track_entry, 0x73C5, 1); // TrackUID
    write_uint_el(&mut track_entry, 0x83, 1); // TrackType = video
    write_str_el(&mut track_entry, 0x86, "V_VP8");
    write_master(&mut track_entry, 0xE0, &video_el);

    let mut tracks_body = Vec::new();
    write_master(&mut tracks_body, 0xAE, &track_entry);
    write_master(&mut segment_body, 0x1654_AE6B, &tracks_body);

    // Clusters
    let first_ts_ms = chunks.first().map_or(0, |(us, _, _)| us / 1000);
    let mut cluster_body = Vec::new();
    let mut cluster_base_ms = first_ts_ms;
    write_uint_el(&mut cluster_body, 0xE7, cluster_base_ms);

    for (ts_us, is_key, payload) in chunks {
        let ts_ms = ts_us / 1000;
        let mut rel = ts_ms.saturating_sub(cluster_base_ms);
        if rel > 30_000 || (*is_key && cluster_body.len() > 16) {
            write_master(&mut segment_body, 0x1F43_B675, &cluster_body);
            cluster_body.clear();
            cluster_base_ms = ts_ms;
            write_uint_el(&mut cluster_body, 0xE7, cluster_base_ms);
            rel = 0;
        }
        let rel_i16 = (rel.min(32_767)) as i16;
        let mut block = Vec::with_capacity(4 + payload.len());
        block.push(0x81); // Track 1 VINT
        block.extend_from_slice(&rel_i16.to_be_bytes());
        block.push(if *is_key { 0x80 } else { 0x00 });
        block.extend_from_slice(payload);
        write_bytes_el(&mut cluster_body, 0xA3, &block);
    }
    write_master(&mut segment_body, 0x1F43_B675, &cluster_body);

    write_master(&mut out, 0x1853_8067, &segment_body);
    out
}

fn write_id(dst: &mut Vec<u8>, id: u32) {
    if id <= 0xFF {
        dst.push(id as u8);
    } else if id <= 0xFFFF {
        dst.extend_from_slice(&(id as u16).to_be_bytes());
    } else if id <= 0xFF_FFFF {
        dst.push((id >> 16) as u8);
        dst.push((id >> 8) as u8);
        dst.push(id as u8);
    } else {
        dst.extend_from_slice(&id.to_be_bytes());
    }
}

fn write_vint_size(dst: &mut Vec<u8>, len: usize) {
    let val = len as u64;
    if val < 0x7F {
        dst.push((val as u8) | 0x80);
    } else if val < 0x3FFF {
        let encoded = (val as u16) | 0x4000;
        dst.extend_from_slice(&encoded.to_be_bytes());
    } else if val < 0x1F_FFFF {
        let encoded = (val as u32) | 0x20_0000;
        dst.push((encoded >> 16) as u8);
        dst.push((encoded >> 8) as u8);
        dst.push(encoded as u8);
    } else {
        let encoded = (val as u32) | 0x1000_0000;
        dst.extend_from_slice(&encoded.to_be_bytes());
    }
}

fn write_master(dst: &mut Vec<u8>, id: u32, body: &[u8]) {
    write_id(dst, id);
    write_vint_size(dst, body.len());
    dst.extend_from_slice(body);
}

fn write_bytes_el(dst: &mut Vec<u8>, id: u32, data: &[u8]) {
    write_id(dst, id);
    write_vint_size(dst, data.len());
    dst.extend_from_slice(data);
}

fn write_str_el(dst: &mut Vec<u8>, id: u32, text: &str) {
    write_bytes_el(dst, id, text.as_bytes());
}

fn write_uint_el(dst: &mut Vec<u8>, id: u32, value: u64) {
    write_id(dst, id);
    let bytes = value.to_be_bytes();
    let first_nz = bytes.iter().position(|&b| b != 0).unwrap_or(7);
    let slice = &bytes[first_nz..];
    write_vint_size(dst, slice.len());
    dst.extend_from_slice(slice);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn muxes_valid_ebml_webm_header() {
        let chunks = vec![
            (0, true, vec![0x30, 0x01, 0x00]),
            (33_333, false, vec![0x31, 0x01, 0x00]),
        ];
        let webm = mux_vp8_webm(640, 360, &chunks);
        assert_eq!(&webm[0..4], &[0x1A, 0x45, 0xDF, 0xA3]);
        assert!(webm.windows(4).any(|w| w == b"webm"));
        assert!(webm.windows(5).any(|w| w == b"V_VP8"));
    }
}
