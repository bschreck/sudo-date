// Implements 7:2:1c, 7:2:1d, 8:1:1a

use base64::Engine as _;
use gloo_net::http::Request;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    AudioBuffer, AudioContext, DistanceModelType, GainNode, OscillatorType, PannerNode,
    PanningModelType,
};

/// Browser Web Audio spatializer (`AudioContext` + HRTF `PannerNode`) for live and archived dates.
#[derive(Clone)]
pub struct SpatialAudioEngine {
    ctx: AudioContext,
    master_gain: GainNode,
    muted: bool,
}

impl SpatialAudioEngine {
    pub fn new() -> Result<Self, String> {
        let ctx = AudioContext::new().map_err(|e| format!("AudioContext init failed: {e:?}"))?;
        let master_gain = ctx
            .create_gain()
            .map_err(|e| format!("GainNode init failed: {e:?}"))?;
        master_gain
            .connect_with_audio_node(&ctx.destination())
            .map_err(|e| format!("Audio destination connect failed: {e:?}"))?;
        master_gain.gain().set_value(0.9);
        Ok(Self {
            ctx,
            master_gain,
            muted: false,
        })
    }

    pub fn resume(&self) {
        let _ = self.ctx.resume();
    }

    #[must_use]
    pub fn is_muted(&self) -> bool {
        self.muted
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        let target = if muted { 0.0 } else { 0.9 };
        self.master_gain.gain().set_value(target);
        if !muted {
            self.resume();
        }
    }

    /// Updates the Web Audio listener pose in 3D world space matching the active camera.
    pub fn update_listener(&self, pos: [f32; 3], forward: [f32; 3], up: [f32; 3]) {
        let listener = self.ctx.listener();
        listener.set_position(f64::from(pos[0]), f64::from(pos[1]), f64::from(pos[2]));
        listener.set_orientation(
            f64::from(forward[0]),
            f64::from(forward[1]),
            f64::from(forward[2]),
            f64::from(up[0]),
            f64::from(up[1]),
            f64::from(up[2]),
        );
    }

    fn create_panner(&self, speaker_pos: [f32; 3]) -> Result<PannerNode, String> {
        let panner = self
            .ctx
            .create_panner()
            .map_err(|e| format!("PannerNode init failed: {e:?}"))?;
        panner.set_panning_model(PanningModelType::Hrtf);
        panner.set_distance_model(DistanceModelType::Inverse);
        panner.set_ref_distance(1.2);
        panner.set_max_distance(32.0);
        panner.set_rolloff_factor(1.1);
        panner.set_position(
            f64::from(speaker_pos[0]),
            f64::from(speaker_pos[1] + 1.55),
            f64::from(speaker_pos[2]),
        );
        panner
            .connect_with_audio_node(&self.master_gain)
            .map_err(|e| format!("Panner connect failed: {e:?}"))?;
        Ok(panner)
    }

    fn play_decoded_buffer(&self, buffer: &AudioBuffer, speaker_pos: [f32; 3]) -> Result<(), String> {
        let panner = self.create_panner(speaker_pos)?;
        let source = self
            .ctx
            .create_buffer_source()
            .map_err(|e| format!("AudioBufferSourceNode failed: {e:?}"))?;
        source.set_buffer(Some(buffer));
        source
            .connect_with_audio_node(&panner)
            .map_err(|e| format!("Source connect failed: {e:?}"))?;
        source
            .start()
            .map_err(|e| format!("Audio source start failed: {e:?}"))?;
        Ok(())
    }

    /// Plays a spatialized `.opus` or audio stem URL at `speaker_pos`.
    pub async fn play_spatial_url(&self, url: &str, speaker_pos: [f32; 3]) -> Result<(), String> {
        if self.muted {
            return Ok(());
        }
        self.resume();
        let resp = Request::get(url)
            .send()
            .await
            .map_err(|e| format!("Audio fetch failed: {e}"))?;
        if !resp.ok() {
            return Err(format!("Audio fetch HTTP {}", resp.status()));
        }
        let bytes = resp
            .binary()
            .await
            .map_err(|e| format!("Audio bytes failed: {e}"))?;
        self.play_spatial_bytes(&bytes, speaker_pos).await
    }

    /// Plays base64-encoded Opus/audio bytes at `speaker_pos`.
    pub async fn play_spatial_base64(
        &self,
        b64: &str,
        speaker_pos: [f32; 3],
    ) -> Result<(), String> {
        if self.muted {
            return Ok(());
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|e| format!("Base64 audio decode failed: {e}"))?;
        self.play_spatial_bytes(&bytes, speaker_pos).await
    }

    /// Decodes raw audio bytes via Web Audio `decodeAudioData` and routes through HRTF `PannerNode`.
    pub async fn play_spatial_bytes(
        &self,
        bytes: &[u8],
        speaker_pos: [f32; 3],
    ) -> Result<(), String> {
        if self.muted || bytes.is_empty() {
            return Ok(());
        }
        self.resume();
        let uint8 = js_sys::Uint8Array::from(bytes);
        let array_buf = uint8.buffer();
        let promise = self
            .ctx
            .decode_audio_data(&array_buf)
            .map_err(|e| format!("decodeAudioData call failed: {e:?}"))?;
        let decoded = JsFuture::from(promise)
            .await
            .map_err(|e| format!("decodeAudioData rejected: {e:?}"))?;
        let buffer: AudioBuffer = decoded
            .dyn_into()
            .map_err(|_| "Decoded value was not AudioBuffer".to_string())?;
        self.play_decoded_buffer(&buffer, speaker_pos)
    }

    /// Plays a gentle spatialized romantic chime for unvoiced partner speech bubbles (`7:2:1d`).
    pub fn play_unvoiced_chime(&self, speaker_pos: [f32; 3]) -> Result<(), String> {
        if self.muted {
            return Ok(());
        }
        self.resume();
        let panner = self.create_panner(speaker_pos)?;
        let env = self
            .ctx
            .create_gain()
            .map_err(|e| format!("GainNode chime failed: {e:?}"))?;
        let osc = self
            .ctx
            .create_oscillator()
            .map_err(|e| format!("OscillatorNode chime failed: {e:?}"))?;

        osc.set_type(OscillatorType::Sine);
        let now = self.ctx.current_time();
        osc.frequency().set_value_at_time(523.25, now).ok();
        osc.frequency()
            .exponential_ramp_to_value_at_time(659.25, now + 0.14)
            .ok();

        env.gain().set_value_at_time(0.001, now).ok();
        env.gain()
            .exponential_ramp_to_value_at_time(0.08, now + 0.04)
            .ok();
        env.gain()
            .exponential_ramp_to_value_at_time(0.0001, now + 0.35)
            .ok();

        osc.connect_with_audio_node(&env)
            .map_err(|e| format!("Osc connect failed: {e:?}"))?;
        env.connect_with_audio_node(&panner)
            .map_err(|e| format!("Env connect failed: {e:?}"))?;
        osc.start_with_when(now)
            .map_err(|e| format!("Osc start failed: {e:?}"))?;
        osc.stop_with_when(now + 0.36)
            .map_err(|e| format!("Osc stop failed: {e:?}"))?;
        Ok(())
    }
}
