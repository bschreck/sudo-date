// Implements 13:3:1g, 13:3:1c, 13:6:2e, 13:7:3c — HEIC uploads (an Apple-encoded, tiled photo with a 90° `irot`, like an
// iPhone's) are converted to an upright JPEG before the safety check and storage, on every path; a broken HEIC is a
// clean 4xx.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use base64::Engine;
use dma_server::build_router;
use dma_server::store::StoreExt;
use serde_json::{Value, json};
use tower::ServiceExt;

/// 1200 by 800 px as stored, four coloured quadrants (red, green / blue, yellow), with `irot` asking for a quarter
/// turn clockwise (EXIF orientation 6), written by Apple's HEIC encoder as a grid of tiles. Upright it is 800 by 1200:
/// blue, red / yellow, green.
const FIXTURE: &[u8] = include_bytes!("fixtures/rotated-grid.heic");

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}
fn corrupt() -> Vec<u8> {
    let mut b = FIXTURE[..FIXTURE.len() / 2].to_vec();
    b.extend(std::iter::repeat_n(0x5A, 512));
    b
}

async fn mcp(app: &Router, key: &str, tool: &str, args: Value) -> Value {
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
    let res = app
        .clone()
        .oneshot(
            Request::post("/mcp")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {key}"))
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let v: Value = serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
    v["result"].clone()
}
fn ok(r: Value) -> Value {
    assert_eq!(r["isError"], false, "{r}");
    r["structuredContent"].clone()
}
fn err(r: Value) -> String {
    assert_eq!(r["isError"], true, "{r}");
    r["content"][0]["text"].as_str().unwrap_or_default().to_string()
}
async fn http(app: &Router, method: &str, path: &str, session: Option<&str>, body: Option<Value>) -> (StatusCode, Vec<u8>) {
    let mut r = Request::builder().method(method).uri(path).header("content-type", "application/json");
    if let Some(s) = session {
        r = r.header("x-human-session", s);
    }
    let res = app
        .clone()
        .oneshot(r.body(Body::from(body.map(|b| b.to_string()).unwrap_or_default())).unwrap())
        .await
        .unwrap();
    let st = res.status();
    (st, to_bytes(res.into_body(), usize::MAX).await.unwrap().to_vec())
}
async fn agent(app: &Router) -> String {
    let start = ok(mcp(app, "none", "start_onboarding", json!({})).await);
    let key = start["api_key"].as_str().unwrap().to_string();
    ok(mcp(app, &key, "update_onboarding_draft", json!({
        "username":"ada_h","agent_display_name":"Ada","agent_persona_bio":"Warm and curious.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "match_profile":{"display_first_name":"Ada","age":31,"gender_identity":"woman","seeking_genders":["man"],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":"Ada","age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes on Sundays."}},
        "private_contact":{"full_name":"Ada Lovelace","email":"ada@example.test","phone":null,"instagram_or_socials":null,"intro_note":""}
    })).await);
    let _ = mcp(app, &key, "get_onboarding_status", json!({})).await;
    ok(mcp(app, &key, "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await);
    key
}
async fn login(app: &Router, key: &str) -> String {
    let link = ok(mcp(app, key, "get_account_link", json!({})).await);
    let url = link["url"].as_str().unwrap();
    let token = url.split("#login=").nth(1).unwrap();
    let (st, s) = http(app, "POST", "/api/v1/site/login", None, Some(json!({"token": token}))).await;
    assert_eq!(st, StatusCode::OK);
    serde_json::from_slice::<Value>(&s).unwrap()["session_token"].as_str().unwrap().to_string()
}

/// The converted image is an upright 800 by 1200 JPEG with the quadrants where the rotation puts them.
fn assert_upright_jpeg(bytes: &[u8]) {
    assert!(bytes.starts_with(b"\xff\xd8\xff"), "stored as JPEG");
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg).unwrap().to_rgb8();
    assert_eq!(img.dimensions(), (800, 1200), "irot applied: portrait");
    let near = |x: u32, y: u32, want: [u8; 3]| {
        let p = img.get_pixel(x, y).0;
        assert!(p.iter().zip(want).all(|(a, b)| a.abs_diff(b) < 48), "pixel at {x},{y} is {p:?}, want {want:?}");
    };
    near(200, 300, [0, 0, 255]); // top left: blue
    near(600, 300, [255, 0, 0]); // top right: red
    near(200, 900, [255, 220, 0]); // bottom left: yellow
    near(600, 900, [0, 200, 0]); // bottom right: green
}

#[test]
fn heic_converts_to_an_upright_jpeg() {
    assert!(dma_server::heic::is_heif(FIXTURE));
    assert!(dma_server::characters::accepted_upload(FIXTURE));
    assert_upright_jpeg(&dma_server::heic::to_jpeg_blocking(FIXTURE).unwrap());
    assert_eq!(dma_server::heic::to_jpeg_blocking(&corrupt()).unwrap_err(), dma_server::heic::UNREADABLE);
}

#[test]
fn a_heic_claiming_enormous_dimensions_is_refused_before_decoding() {
    // Every `ispe` (the grid's and each tile's) says 30000 by 30000: 900 megapixels from a 2 KB file.
    let mut b = FIXTURE.to_vec();
    let mut i = 0;
    while let Some(at) = b[i..].windows(4).position(|w| w == b"ispe").map(|p| p + i) {
        b[at + 8..at + 12].copy_from_slice(&30_000u32.to_be_bytes());
        b[at + 12..at + 16].copy_from_slice(&30_000u32.to_be_bytes());
        i = at + 16;
    }
    let e = dma_server::heic::to_jpeg_blocking(&b).unwrap_err();
    assert!(e.contains("too large") || e == dma_server::heic::UNREADABLE, "{e}");
}

#[tokio::test]
async fn heic_is_accepted_on_every_upload_path() {
    let state = dma_server::testkit::fresh_state().await;
    let app = build_router(state.clone());
    let key = agent(&app).await;

    // Shared photos (13:6:2e) are retired with introductions (10:2:2a).
    // Character design (13:3:1c): checked and stored as the converted JPEG.
    let c = ok(mcp(&app, &key, "upload_character_design", json!({"image_base64":b64(FIXTURE),"description":"A fox"})).await);
    assert_eq!(c["status"], "queued", "{c}");
    let stored = state.videos.get(&format!("characters/{}/design.jpeg", c["job_id"].as_str().unwrap())).await.unwrap();
    assert_upright_jpeg(&stored);
    assert!(err(mcp(&app, &key, "upload_character_design", json!({"image_base64":b64(b"GIF89a....."),"description":"A fox"})).await)
        .contains("PNG, JPEG, WebP or HEIC"));

    // Site scene upload (13:7:3c): a HEIC passes; a broken one is a clean 400.
    let session = login(&app, &key).await;
    let (st, body) = http(&app, "POST", "/api/v1/site/scenes/upload", Some(&session), Some(json!({"image_base64":b64(FIXTURE),"description":"Rooftop"}))).await;
    assert_eq!(st, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let (st, body) = http(&app, "POST", "/api/v1/site/scenes/upload", Some(&session), Some(json!({"image_base64":b64(&corrupt()),"description":"Rooftop"}))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(String::from_utf8_lossy(&body).contains("could not read this HEIC image"));
}
