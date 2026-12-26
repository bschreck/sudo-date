// Implements 7:2:1a, 7:2:2b, 11:1:1b
use crate::*;
use async_trait::async_trait;
use base64::Engine;
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct VoiceOutput {
    pub audio: Vec<u8>,
    pub content_type: String,
    pub billed_characters: usize,
    pub alignment: Value,
}
#[async_trait]
pub trait VoiceSynthService: Send + Sync {
    async fn synthesize(&self, config: &VoiceConfig, text: &str) -> Result<VoiceOutput>;
}
pub struct MockVoiceSynthService;
#[async_trait]
impl VoiceSynthService for MockVoiceSynthService {
    async fn synthesize(&self, _: &VoiceConfig, text: &str) -> Result<VoiceOutput> {
        let p = EmotiveMarkupParser::parse(text).map_err(|e| ApiError::bad(e.to_string()))?;
        let display = p.display_text.replace('*', "");
        let chars: Vec<_> = display.chars().map(|c| c.to_string()).collect();
        let duration_ms = (chars.len() as u32 * 35).max(400);
        let count = chars.len().max(1) as f64;
        Ok(VoiceOutput {
            audio: mock_opus_silence(text, duration_ms),
            content_type: "audio/ogg".into(),
            billed_characters: text.chars().count(),
            alignment: json!({"characters":chars,"character_start_times_seconds":(0..display.chars().count()).map(|i|i as f64/count*duration_ms as f64/1000.).collect::<Vec<_>>(),"character_end_times_seconds":(0..display.chars().count()).map(|i|(i+1)as f64/count*duration_ms as f64/1000.).collect::<Vec<_>>(),"mock":true,"silence_fixture":true}),
        })
    }
}
pub struct ElevenLabsVoiceSynthService {
    client: reqwest::Client,
    key: String,
}
impl ElevenLabsVoiceSynthService {
    pub fn new(key: String) -> Result<Self> {
        if key.is_empty() {
            return Err(ApiError::unavailable("voice credentials missing"));
        }
        Ok(Self {
            client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .map_err(|_| ApiError::internal())?,
            key,
        })
    }
}
#[async_trait]
impl VoiceSynthService for ElevenLabsVoiceSynthService {
    async fn synthesize(&self, c: &VoiceConfig, text: &str) -> Result<VoiceOutput> {
        let parsed = EmotiveMarkupParser::parse(text).map_err(|e| ApiError::bad(e.to_string()))?;
        if !c
            .voice_id
            .chars()
            .all(|x| x.is_ascii_alphanumeric() || x == '_')
        {
            return Err(ApiError::bad("invalid voice id"));
        }
        let response=self.client.post(format!("https://api.elevenlabs.io/v1/text-to-speech/{}/stream/with-timestamps",c.voice_id)).query(&[("output_format","opus_48000_64")]).header("xi-api-key",&self.key).json(&json!({"text":parsed.raw_emotive_text,"model_id":"eleven_v3","voice_settings":{"stability":c.stability,"similarity_boost":c.similarity_boost,"style":c.style}})).send().await.map_err(|_|ApiError::unavailable("voice provider connection failed"))?;
        if !response.status().is_success() {
            return Err(ApiError::unavailable("voice provider rejected request"));
        }
        use futures::StreamExt;
        let mut stream = response.bytes_stream();
        let mut pending = Vec::new();
        let mut total = 0usize;
        let mut audio = Vec::new();
        let mut alignment = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| ApiError::unavailable("voice stream interrupted"))?;
            total = total
                .checked_add(chunk.len())
                .ok_or_else(ApiError::internal)?;
            if total > 8 * 1024 * 1024 {
                return Err(ApiError::unavailable("voice stream exceeds limit"));
            }
            pending.extend_from_slice(&chunk);
            while let Some(end) = pending.iter().position(|b| *b == b'\n') {
                let line: Vec<_> = pending.drain(..=end).collect();
                parse_voice_line(&line, &mut audio, &mut alignment)?;
            }
        }
        if !pending.is_empty() {
            parse_voice_line(&pending, &mut audio, &mut alignment)?;
        }
        if audio.is_empty() {
            return Err(ApiError::unavailable("empty provider audio"));
        }
        Ok(VoiceOutput {
            audio,
            content_type: "audio/ogg".into(),
            billed_characters: text.chars().count(),
            alignment: json!(alignment),
        })
    }
}
fn parse_voice_line(line: &[u8], audio: &mut Vec<u8>, alignment: &mut Vec<Value>) -> Result<()> {
    if line.iter().all(u8::is_ascii_whitespace) {
        return Ok(());
    }
    let v: Value = serde_json::from_slice(line)
        .map_err(|_| ApiError::unavailable("invalid voice provider response"))?;
    if let Some(encoded) = v["audio_base64"].as_str() {
        audio.extend(
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .map_err(|_| ApiError::unavailable("invalid provider audio"))?,
        );
    }
    if let Some(a) = v.get("alignment") {
        alignment.push(a.clone())
    }
    Ok(())
}
fn ogg_page(packet: &[u8], serial: u32, seq: u32, granule: u64, flags: u8) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend(b"OggS");
    p.push(0);
    p.push(flags);
    p.extend(granule.to_le_bytes());
    p.extend(serial.to_le_bytes());
    p.extend(seq.to_le_bytes());
    p.extend([0u8; 4]);
    let segments = packet.len() / 255 + 1;
    p.push(segments as u8);
    p.extend(std::iter::repeat_n(255u8, packet.len() / 255));
    p.push((packet.len() % 255) as u8);
    p.extend(packet);
    let mut crc = 0u32;
    for byte in &p {
        crc ^= (*byte as u32) << 24;
        for _ in 0..8 {
            crc = if crc & 0x80000000 != 0 {
                (crc << 1) ^ 0x04c11db7
            } else {
                crc << 1
            };
        }
    }
    p[22..26].copy_from_slice(&crc.to_le_bytes());
    p
}
/// Valid deterministic mono Ogg Opus silence; no speech or external provider is implied.
fn mock_opus_silence(seed: &str, duration_ms: u32) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(seed.as_bytes());
    let serial = u32::from_le_bytes(digest[..4].try_into().unwrap());
    let mut head = b"OpusHead".to_vec();
    head.extend([1, 1]);
    head.extend(0u16.to_le_bytes());
    head.extend(48000u32.to_le_bytes());
    head.extend(0i16.to_le_bytes());
    head.push(0);
    let mut tags = b"OpusTags".to_vec();
    tags.extend(8u32.to_le_bytes());
    tags.extend(b"dma-mock");
    tags.extend(0u32.to_le_bytes());
    let mut out = ogg_page(&head, serial, 0, 0, 2);
    out.extend(ogg_page(&tags, serial, 1, 0, 0));
    let frames = duration_ms.div_ceil(20).max(1);
    for i in 0..frames {
        out.extend(ogg_page(
            &[0xf8, 0xff, 0xfe],
            serial,
            i + 2,
            (i as u64 + 1) * 960,
            if i + 1 == frames { 4 } else { 0 },
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ogg_silence_has_headers_crc_and_monotonic_granules() {
        let bytes = mock_opus_silence("fixture", 400);
        assert_eq!(bytes, mock_opus_silence("fixture", 400));
        let mut offset = 0;
        let mut pages = 0;
        let mut previous = 0;
        while offset < bytes.len() {
            assert_eq!(&bytes[offset..offset + 4], b"OggS");
            let segments = bytes[offset + 26] as usize;
            let size = bytes[offset + 27..offset + 27 + segments]
                .iter()
                .map(|v| *v as usize)
                .sum::<usize>();
            let end = offset + 27 + segments + size;
            let mut page = bytes[offset..end].to_vec();
            let stored = u32::from_le_bytes(page[22..26].try_into().unwrap());
            page[22..26].fill(0);
            let mut crc = 0u32;
            for b in page {
                crc ^= (b as u32) << 24;
                for _ in 0..8 {
                    crc = if crc & 0x80000000 != 0 {
                        (crc << 1) ^ 0x04c11db7
                    } else {
                        crc << 1
                    }
                }
            }
            assert_eq!(stored, crc);
            let granule = u64::from_le_bytes(bytes[offset + 6..offset + 14].try_into().unwrap());
            assert!(granule >= previous);
            previous = granule;
            offset = end;
            pages += 1;
        }
        assert_eq!(pages, 22);
        assert_eq!(previous, 19200);
        assert!(bytes.windows(8).any(|w| w == b"OpusHead"));
        assert!(bytes.windows(8).any(|w| w == b"OpusTags"));
    }
    #[test]
    fn incremental_provider_line_rejects_invalid_audio() {
        let mut audio = vec![];
        let mut align = vec![];
        parse_voice_line(
            b"{\"audio_base64\":\"aGk=\",\"alignment\":{\"characters\":[\"h\",\"i\"]}}\n",
            &mut audio,
            &mut align,
        )
        .unwrap();
        assert_eq!(audio, b"hi");
        assert_eq!(align.len(), 1);
        assert!(
            parse_voice_line(b"{\"audio_base64\":\"!invalid\"}", &mut audio, &mut align).is_err()
        );
    }
}
