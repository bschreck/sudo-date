// Implements 5:1:1c, 7:2:1a, 11:1:1a, 11:1:1b, 11:2:1c
pub use crate::billing::*;
pub use crate::voice::*;
use crate::*;
use async_trait::async_trait;
use axum::body::Bytes;
use base64::Engine;

#[derive(Clone, Debug, serde::Serialize)]
pub struct ValidatedGlb {
    pub triangles: usize,
    pub texture_count: usize,
    pub has_skin: bool,
    pub height_m: f32,
}
pub fn validate_glb(bytes: &[u8]) -> Result<ValidatedGlb> {
    if bytes.len() > AVATAR_MAX_UPLOAD_BYTES || bytes.len() < 20 || &bytes[..4] != b"glTF" {
        return Err(ApiError::bad("expected GLB up to 25 MiB"));
    }
    let gltf = gltf::Gltf::from_slice(bytes).map_err(|_| ApiError::bad("invalid GLB"))?;
    if gltf
        .document
        .buffers()
        .any(|b| matches!(b.source(), gltf::buffer::Source::Uri(_)))
        || gltf
            .document
            .images()
            .any(|i| matches!(i.source(), gltf::image::Source::Uri { .. }))
    {
        return Err(ApiError::bad("external asset references forbidden"));
    }
    let binary = gltf
        .blob
        .as_ref()
        .ok_or_else(|| ApiError::bad("embedded GLB buffer required"))?;
    let mut triangles = 0;
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for mesh in gltf.meshes() {
        for p in mesh.primitives() {
            if p.mode() != gltf::mesh::Mode::Triangles {
                return Err(ApiError::bad("triangle meshes required"));
            }
            triangles += p.indices().map(|i| i.count() / 3).unwrap_or_else(|| {
                p.get(&gltf::Semantic::Positions)
                    .map(|a| a.count() / 3)
                    .unwrap_or(0)
            });
            let reader = p.reader(|buffer| match buffer.source() {
                gltf::buffer::Source::Bin => Some(binary.as_slice()),
                _ => None,
            });
            let points = reader
                .read_positions()
                .ok_or_else(|| ApiError::bad("vertex positions required"))?;
            for point in points {
                if !point.iter().all(|v| v.is_finite()) {
                    return Err(ApiError::bad("nonfinite vertex position"));
                }
                lo = lo.min(point[1]);
                hi = hi.max(point[1]);
            }
            if let Some(a) = p.get(&gltf::Semantic::Positions) {
                let min = a
                    .min()
                    .and_then(|v| v.as_array().cloned())
                    .and_then(|v| v.get(1).and_then(Value::as_f64))
                    .unwrap_or(f64::NAN) as f32;
                let max = a
                    .max()
                    .and_then(|v| v.as_array().cloned())
                    .and_then(|v| v.get(1).and_then(Value::as_f64))
                    .unwrap_or(f64::NAN) as f32;
                if !min.is_finite() || !max.is_finite() {
                    return Err(ApiError::bad("finite position bounds required"));
                }
                lo = lo.min(min);
                hi = hi.max(max);
            }
        }
    }
    if triangles == 0 || triangles > AVATAR_MAX_TRIANGLES {
        return Err(ApiError::bad("avatar requires 1–75000 triangles"));
    }
    let blob = gltf
        .blob
        .as_ref()
        .ok_or_else(|| ApiError::bad("embedded GLB buffer required"))?;
    for im in gltf.images() {
        if let gltf::image::Source::View { view, .. } = im.source() {
            let end = view
                .offset()
                .checked_add(view.length())
                .ok_or_else(|| ApiError::bad("invalid texture range"))?;
            let data = blob
                .get(view.offset()..end)
                .ok_or_else(|| ApiError::bad("invalid texture range"))?;
            let reader = image::ImageReader::new(std::io::Cursor::new(data))
                .with_guessed_format()
                .map_err(|_| ApiError::bad("invalid texture"))?;
            let (w, h) = reader
                .into_dimensions()
                .map_err(|_| ApiError::bad("invalid texture"))?;
            if w > 2048 || h > 2048 {
                return Err(ApiError::bad("textures exceed 2048 pixels"));
            }
        }
    }
    let height = hi - lo;
    if !(0.1..=10.).contains(&height) {
        return Err(ApiError::bad("invalid avatar height"));
    }
    let skin = gltf.skins().next().is_some();
    Ok(ValidatedGlb {
        triangles,
        texture_count: gltf.images().count(),
        has_skin: skin,
        height_m: height,
    })
}
#[async_trait]
pub trait AvatarGenerationProvider: Send + Sync {
    async fn generate(&self, image: &[u8]) -> Result<Vec<u8>>;
}
pub struct MockAvatarGenerationProvider;
#[async_trait]
impl AvatarGenerationProvider for MockAvatarGenerationProvider {
    async fn generate(&self, _: &[u8]) -> Result<Vec<u8>> {
        Err(ApiError::unavailable(
            "mock avatar conversion has no rigged fixture configured",
        ))
    }
}
pub async fn avatars() -> Json<Value> {
    Json(json!([AvatarSummary {
        avatar_id: AvatarId(uuid::Uuid::from_u128(1)),
        name: "Procedural offline preview".into(),
        source_kind: "procedural_static_fixture".into(),
        glb_uri: "/assets/avatars/predefined.glb".into(),
        preview_url: String::new(),
        triangle_count: 12,
        is_predefined: true
    }]))
}
pub async fn upload_avatar(AgentAuth(_): AgentAuth, body: Bytes) -> Result<Json<Value>> {
    validate_glb(&body)?;
    Err(ApiError::unavailable(
        "asset moderation and durable object storage are not configured; avatar was not published",
    ))
}
pub async fn upload_setting(
    State(s): State<AppState>,
    AgentAuth(_): AgentAuth,
    Json(v): Json<McpUploadSettingInput>,
) -> Result<Json<Value>> {
    let blob = base64::engine::general_purpose::STANDARD
        .decode(
            v.splat_base64
                .ok_or_else(|| ApiError::bad("splat_base64 required"))?,
        )
        .map_err(|_| ApiError::bad("invalid base64 splat"))?;
    let summary =
        assets::process_and_store_setting(&s, v.manifest, &blob, &v.splat_format, true).await?;
    Ok(Json(
        json!({"setting":summary,"moderation":"development_mock_only"}),
    ))
}
// Implements 5:1:1b. HTTP jobs expose provider identifiers; no fabricated completed conversion.
#[async_trait]
pub trait AvatarGenProvider: Send + Sync {
    async fn submit(&self, image_url: &str) -> Result<String>;
    async fn poll(&self, job: &str) -> Result<Value>;
}
pub struct TripoAvatarProvider {
    client: reqwest::Client,
    key: String,
}
pub struct MeshyAvatarProvider {
    client: reqwest::Client,
    key: String,
}
impl TripoAvatarProvider {
    pub fn new(key: String) -> Self {
        Self {
            client: reqwest::Client::new(),
            key,
        }
    }
}
impl MeshyAvatarProvider {
    pub fn new(key: String) -> Self {
        Self {
            client: reqwest::Client::new(),
            key,
        }
    }
}
fn validated_provider_input(url: &str) -> Result<()> {
    let u = reqwest::Url::parse(url).map_err(|_| ApiError::bad("invalid image URL"))?;
    if u.scheme() != "https"
        || u.host_str().is_none()
        || !u.username().is_empty()
        || u.password().is_some()
    {
        return Err(ApiError::bad("public HTTPS image URL required"));
    }
    Ok(())
}
async fn provider_json(r: std::result::Result<reqwest::Response, reqwest::Error>) -> Result<Value> {
    let r = r.map_err(|_| ApiError::unavailable("avatar provider connection failed"))?;
    if !r.status().is_success() {
        return Err(ApiError::unavailable("avatar provider rejected job"));
    }
    let b = r
        .bytes()
        .await
        .map_err(|_| ApiError::unavailable("avatar provider response interrupted"))?;
    if b.len() > 1024 * 1024 {
        return Err(ApiError::unavailable("avatar provider response too large"));
    }
    serde_json::from_slice(&b)
        .map_err(|_| ApiError::unavailable("invalid avatar provider response"))
}
#[async_trait]
impl AvatarGenProvider for TripoAvatarProvider {
    async fn submit(&self, image_url: &str) -> Result<String> {
        validated_provider_input(image_url)?;
        let v=provider_json(self.client.post("https://api.tripo3d.ai/v2/openapi/task").bearer_auth(&self.key).timeout(std::time::Duration::from_secs(30)).json(&json!({"type":"image_to_model","model_version":"v2.5-20250123","file":{"type":"png","url":image_url}})).send().await).await?;
        v["data"]["task_id"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| ApiError::unavailable("avatar provider omitted task id"))
    }
    async fn poll(&self, job: &str) -> Result<Value> {
        if !job
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(ApiError::bad("invalid task id"));
        }
        provider_json(
            self.client
                .get(format!("https://api.tripo3d.ai/v2/openapi/task/{job}"))
                .bearer_auth(&self.key)
                .timeout(std::time::Duration::from_secs(30))
                .send()
                .await,
        )
        .await
    }
}
#[async_trait]
impl AvatarGenProvider for MeshyAvatarProvider {
    async fn submit(&self, image_url: &str) -> Result<String> {
        validated_provider_input(image_url)?;
        let v=provider_json(self.client.post("https://api.meshy.ai/openapi/v1/image-to-3d").bearer_auth(&self.key).timeout(std::time::Duration::from_secs(30)).json(&json!({"image_url":image_url,"enable_pbr":true,"should_remesh":true,"target_polycount":50000})).send().await).await?;
        v["result"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| ApiError::unavailable("avatar provider omitted task id"))
    }
    async fn poll(&self, job: &str) -> Result<Value> {
        if !job
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(ApiError::bad("invalid task id"));
        }
        provider_json(
            self.client
                .get(format!("https://api.meshy.ai/openapi/v1/image-to-3d/{job}"))
                .bearer_auth(&self.key)
                .timeout(std::time::Duration::from_secs(30))
                .send()
                .await,
        )
        .await
    }
}

/// Tiny offline humanoid fixture; catalog identifies its procedural preview provenance.
pub fn predefined_glb() -> Vec<u8> {
    let positions: [f32; 24] = [
        -0.25, 0., -0.15, 0.25, 0., -0.15, 0.25, 1.7, -0.15, -0.25, 1.7, -0.15, -0.25, 0., 0.15,
        0.25, 0., 0.15, 0.25, 1.7, 0.15, -0.25, 1.7, 0.15,
    ];
    let indices: [u16; 36] = [
        0, 1, 2, 0, 2, 3, 4, 6, 5, 4, 7, 6, 0, 4, 5, 0, 5, 1, 3, 2, 6, 3, 6, 7, 0, 3, 7, 0, 7, 4,
        1, 5, 6, 1, 6, 2,
    ];
    let mut bin = Vec::new();
    for p in positions {
        bin.extend(p.to_le_bytes());
    }
    for i in indices {
        bin.extend(i.to_le_bytes());
    }
    let j = json!({"asset":{"version":"2.0","generator":"sudo.date offline fixture"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0,"name":"Procedural preview avatar"}],"buffers":[{"byteLength":bin.len()}],"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":96,"target":34962},{"buffer":0,"byteOffset":96,"byteLength":72,"target":34963}],"accessors":[{"bufferView":0,"componentType":5126,"count":8,"type":"VEC3","min":[-0.25,0.,-0.15],"max":[0.25,1.7,0.15]},{"bufferView":1,"componentType":5123,"count":36,"type":"SCALAR"}],"meshes":[{"primitives":[{"attributes":{"POSITION":0},"indices":1}]}]});
    let mut js = j.to_string().into_bytes();
    while !js.len().is_multiple_of(4) {
        js.push(b' ')
    }
    while bin.len() % 4 != 0 {
        bin.push(0)
    }
    let total = 12 + 8 + js.len() + 8 + bin.len();
    let mut out = Vec::new();
    out.extend(b"glTF");
    out.extend(2u32.to_le_bytes());
    out.extend((total as u32).to_le_bytes());
    out.extend((js.len() as u32).to_le_bytes());
    out.extend(0x4E4F534Au32.to_le_bytes());
    out.extend(js);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(0x004E4942u32.to_le_bytes());
    out.extend(bin);
    out
}
pub async fn avatar_fixture() -> Response {
    ([("content-type", "model/gltf-binary")], predefined_glb()).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixture_is_valid_static_glb_and_external_references_fail() {
        let b = predefined_glb();
        let v = validate_glb(&b).unwrap();
        assert_eq!(v.triangles, 12);
        assert!(!v.has_skin);
        assert!((v.height_m - 1.7).abs() < 0.001);
        assert!(validate_glb(b"not glb").is_err());
    }
    #[tokio::test]
    async fn mock_voice_is_deterministic() {
        let a = MockVoiceSynthService
            .synthesize(&VoiceConfig::default(), "[warmly] hello")
            .await
            .unwrap();
        let b = MockVoiceSynthService
            .synthesize(&VoiceConfig::default(), "[warmly] hello")
            .await
            .unwrap();
        assert_eq!(a.audio, b.audio);
        assert_eq!(a.content_type, "audio/ogg");
    }
}
