// Implements 2:1:1a, 2:2:2b, 2:2:3a, 2:4:2b, 4:3:2c, 5:1:1b, 5:1:1c, 5:2:1b, 5:2:1c, 7:2:1d, 8:1:1a, 8:2:2a, 9:2:1a, 9:2:1d, 10:2:1a, 11:2:1a
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use chrono::{Duration, Utc};
use dma_domain::*;
use dma_proto::*;
use dma_server::{AppState, ContactCardCipher, InMemoryStore, build_router};
use futures::StreamExt;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio_tungstenite::{connect_async, tungstenite::client::IntoClientRequest};
use tower::ServiceExt;

type TestSocket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn ws_connect(url: &str, human: Option<&str>, agent: Option<&str>) -> TestSocket {
    let mut request = url.into_client_request().unwrap();
    if let Some(token) = human {
        request
            .headers_mut()
            .insert("x-human-session", token.parse().unwrap());
    }
    if let Some(token) = agent {
        request
            .headers_mut()
            .insert("authorization", format!("Bearer {token}").parse().unwrap());
    }
    connect_async(request).await.unwrap().0
}

async fn ws_next_json(socket: &mut TestSocket) -> Value {
    let msg = tokio::time::timeout(std::time::Duration::from_secs(3), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_str(msg.to_text().unwrap()).unwrap()
}

async fn call_json(
    app: &Router,
    method: &str,
    path: &str,
    human: Option<&str>,
    agent: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    if let Some(token) = human {
        request = request.header("x-human-session", token);
    }
    if let Some(token) = agent {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 32 * 1024 * 1024)
        .await
        .unwrap();
    let value = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({"bytes": bytes.len()}));
    (status, value)
}

async fn ok_json(
    app: &Router,
    method: &str,
    path: &str,
    human: Option<&str>,
    agent: Option<&str>,
    body: Value,
) -> Value {
    let (status, value) = call_json(app, method, path, human, agent, body).await;
    assert!(status.is_success(), "{method} {path}: {status}, {value}");
    value
}

async fn login_human(app: &Router, email: &str) -> String {
    let start = ok_json(
        app,
        "POST",
        "/api/v1/auth/magic-link",
        None,
        None,
        json!({"email": email}),
    )
    .await;
    let token = start["development_magic_token"].as_str().unwrap();
    let verified = ok_json(
        app,
        "POST",
        "/api/v1/auth/verify",
        None,
        None,
        json!({"token": token}),
    )
    .await;
    verified["session_token"].as_str().unwrap().to_owned()
}

fn sample_patch(username: &str, gender: &str, seeking: &str) -> OnboardingDraftPatch {
    OnboardingDraftPatch {
        username: Some(username.into()),
        agent_display_name: Some(format!("{username} companion")),
        agent_persona_bio: Some("Warm and curious conversationalist".into()),
        typical_tasks: Some(vec!["research".into()]),
        task_relationship_summary: Some("Helps organize reading notes and weekend hikes.".into()),
        match_profile: Some(HumanMatchProfilePrivate {
            display_first_name: username.into(),
            age: 29,
            gender_identity: gender.into(),
            seeking_genders: vec![seeking.into()],
            min_age: 24,
            max_age: 38,
            location_city: "San Francisco".into(),
            location_lat: 37.77,
            location_lng: -122.42,
            max_distance_km: 50,
            relationship_goals: "long term".into(),
            values_summary: "curiosity kindness".into(),
            hobbies_and_lifestyle: "books espresso".into(),
            humor_and_communication: "warm".into(),
            dealbreakers: vec![],
            public_human_blurb: PublicHumanBlurb {
                display_first_name: username.into(),
                age: 29,
                city_region: "San Francisco".into(),
                relationship_goals: "long term".into(),
                public_interests: vec!["books".into(), "espresso".into()],
                blurb_text: "Loves weekend espresso walks and bookshops.".into(),
            },
            open_to_long_distance: true,
            lifestyle: Default::default(),
            hard_dealbreakers: vec![],
        }.into()),
        contact_card: Some(HumanContactCard {
            full_name: format!("Human {username}"),
            email: format!("{username}@example.invalid"),
            phone: None,
            instagram_or_socials: None,
            intro_note: "Looking forward to meeting".into(),
        }.into()),
        ..Default::default()
    }
}

fn multipart_body(boundary: &str, parts: &[(&str, Option<&str>, Option<&str>, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, filename, content_type, data) in parts {
        out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        if let Some(fname) = filename {
            out.extend_from_slice(
                format!(
                    "Content-Disposition: form-data; name=\"{name}\"; filename=\"{fname}\"\r\n"
                )
                .as_bytes(),
            );
        } else {
            out.extend_from_slice(
                format!("Content-Disposition: form-data; name=\"{name}\"\r\n").as_bytes(),
            );
        }
        if let Some(ct) = content_type {
            out.extend_from_slice(format!("Content-Type: {ct}\r\n").as_bytes());
        }
        out.extend_from_slice(b"\r\n");
        out.extend_from_slice(data);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    out
}

fn png_1x1() -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(1, 1, image::Rgba([240, 128, 96, 255]));
    let mut buf = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
        .unwrap();
    buf
}

#[tokio::test]
async fn onboarding_ws_events_human_editing_and_inline_activation() {
    let state = dma_server::testkit::fresh_state().await;
    let app = build_router(state.clone());
    let human = login_human(&app, "onboard-human@example.invalid").await;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let live_app = app.clone();
    let server = tokio::spawn(async move { axum::serve(listener, live_app).await.unwrap() });

    let start = ok_json(
        &app,
        "POST",
        "/api/v1/onboarding/start",
        Some(&human),
        None,
        json!({}),
    )
    .await;
    let pair_token = start["pair_token"].as_str().unwrap().to_owned();

    let mut ws = ws_connect(
        &format!("ws://{addr}/api/v1/onboarding/{pair_token}/ws"),
        Some(&human),
        None,
    )
    .await;

    // Human edits draft BEFORE agent claim via ?pair_token=...
    let pre_patch = sample_patch("pre_claim_agent", "woman", "man");
    ok_json(
        &app,
        "PATCH",
        &format!("/api/v1/onboarding/draft?pair_token={pair_token}"),
        Some(&human),
        None,
        serde_json::to_value(&pre_patch).unwrap(),
    )
    .await;

    let ev1 = ws_next_json(&mut ws).await;
    let parsed1: OnboardingWsEvent = serde_json::from_value(ev1).unwrap();
    assert!(matches!(parsed1, OnboardingWsEvent::DraftUpdated { .. }));

    // Agent claims session
    let claim = ok_json(
        &app,
        "POST",
        &format!("/api/v1/onboarding/{pair_token}/claim"),
        None,
        None,
        json!({"agent_name": "pre_claim_agent"}),
    )
    .await;
    let prov = claim["provisional_token"].as_str().unwrap().to_owned();

    let ev2 = ws_next_json(&mut ws).await;
    let parsed2: OnboardingWsEvent = serde_json::from_value(ev2).unwrap();
    match parsed2 {
        OnboardingWsEvent::SessionClaimed { status } => assert_eq!(status, "co_editing"),
        other => panic!("unexpected event: {other:?}"),
    }

    // Agent bearer token remains forbidden on /activate
    assert_eq!(
        call_json(
            &app,
            "POST",
            "/api/v1/onboarding/activate",
            None,
            Some(&prov),
            json!({})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );

    // Human activates with inline final patch
    let final_patch = OnboardingDraftPatch {
        agent_display_name: Some("Updated Final Companion".into()),
        ..Default::default()
    };
    let activated = ok_json(
        &app,
        "POST",
        "/api/v1/onboarding/activate",
        Some(&human),
        None,
        json!({
            "pair_token": pair_token,
            "patch": final_patch,
        }),
    )
    .await;
    assert_eq!(activated["username"], "pre_claim_agent");

    let ev3 = ws_next_json(&mut ws).await;
    let parsed3: OnboardingWsEvent = serde_json::from_value(ev3).unwrap();
    match parsed3 {
        OnboardingWsEvent::Activated { username } => {
            assert_eq!(username.as_str(), "pre_claim_agent");
        }
        other => panic!("unexpected event: {other:?}"),
    }

    let me = ok_json(&app, "GET", "/api/v1/agent/me", None, Some(&prov), json!({})).await;
    assert_eq!(me["agent"]["agent_display_name"], "Updated Final Companion");
    server.abort();
}

#[tokio::test]
async fn cookies_verify_redirect_and_oauth_routes() {
    // Dev http:// omits Secure; https:// or !development includes Secure
    let mut state = dma_server::testkit::fresh_state().await;
    let app = build_router(state.clone());

    let start = ok_json(
        &app,
        "POST",
        "/api/v1/auth/magic-link",
        None,
        None,
        json!({"email": "browser@example.invalid"}),
    )
    .await;
    let tok = start["development_magic_token"].as_str().unwrap();

    // Browser GET /api/v1/auth/verify?token=... with Accept: text/html returns 303 -> /
    let html_resp = app
        .clone()
        .oneshot(
            Request::get(format!("/api/v1/auth/verify?token={tok}"))
                .header("accept", "text/html,application/xhtml+xml")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(html_resp.status(), StatusCode::SEE_OTHER);
    assert_eq!(html_resp.headers()["location"], "/");
    let cookie = html_resp.headers()["set-cookie"].to_str().unwrap();
    assert!(cookie.contains("HttpOnly"));
    assert!(!cookie.contains("Secure"));

    // HTTPS public_origin sets Secure
    state.public_origin = "https://sudo.date".into();
    let https_app = build_router(state.clone());
    let start2 = ok_json(
        &https_app,
        "POST",
        "/api/v1/auth/magic-link",
        None,
        None,
        json!({"email": "https@example.invalid"}),
    )
    .await;
    let tok2 = start2["development_magic_token"].as_str().unwrap();
    let json_resp = https_app
        .clone()
        .oneshot(
            Request::get(format!("/api/v1/auth/verify?token={tok2}"))
                .header("accept", "application/json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(json_resp.status(), StatusCode::OK);
    assert!(
        json_resp.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .contains("Secure")
    );

    // 13:7:8a: the 3D-era sign-in stub is gone; Google sign-in starts at /api/v1/site/sso/start.
    let (st, _) = call_json(&app, "GET", "/api/v1/auth/oauth/google", None, None, json!({})).await;
    assert_ne!(st, StatusCode::TEMPORARY_REDIRECT);
}

#[tokio::test]
async fn avatars_from_images_upload_and_custom_setting_transcode() {
    let state = dma_server::testkit::fresh_state().await;
    let app = build_router(state.clone());
    let human = login_human(&app, "asset-creator@example.invalid").await;

    // 1. /api/v1/avatars/from-images with valid PNG in dev
    let png = png_1x1();
    let boundary = "----dma-test-boundary";
    let body = multipart_body(boundary, &[("images", Some("photo.png"), Some("image/png"), &png)]);
    let resp = app
        .clone()
        .oneshot(
            Request::post("/api/v1/avatars/from-images")
                .header("x-human-session", &human)
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let av: AvatarSummary = serde_json::from_slice(
        &to_bytes(resp.into_body(), 1024 * 1024).await.unwrap(),
    )
    .unwrap();
    assert_eq!(av.triangle_count, 12);
    assert!(av.glb_uri.starts_with("/api/v1/assets/avatar/"));

    // Fetch generated avatar GLB as authenticated human
    let glb_resp = app
        .clone()
        .oneshot(
            Request::get(&av.glb_uri)
                .header("x-human-session", &human)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(glb_resp.status(), StatusCode::OK);

    // Invalid image bytes rejected with 400
    let bad_body = multipart_body(
        boundary,
        &[("images", Some("bad.png"), Some("image/png"), b"not-a-png")],
    );
    let bad_resp = app
        .clone()
        .oneshot(
            Request::post("/api/v1/avatars/from-images")
                .header("x-human-session", &human)
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(bad_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

    // 2. /api/v1/avatars/upload accepts multipart GLB from HumanAuth
    let glb_bytes = dma_server::services::predefined_glb();
    let av_mp = multipart_body(
        boundary,
        &[
            ("name", None, None, b"Custom Rig"),
            ("avatar", Some("custom.glb"), Some("model/gltf-binary"), &glb_bytes),
        ],
    );
    let av_resp = app
        .clone()
        .oneshot(
            Request::post("/api/v1/avatars/upload")
                .header("x-human-session", &human)
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(av_mp))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(av_resp.status(), StatusCode::OK);
    let uploaded_av: AvatarSummary = serde_json::from_slice(
        &to_bytes(av_resp.into_body(), 1024 * 1024).await.unwrap(),
    )
    .unwrap();
    assert_eq!(uploaded_av.name, "Custom Rig");

    // 3. /api/v1/settings multipart upload with .ply transcodes to .spz, extracts light probe & nav_polygons
    let ply = b"ply\nformat ascii 1.0\nelement vertex 2\nproperty float x\nproperty float y\nproperty float z\nproperty float f_dc_0\nproperty float f_dc_1\nproperty float f_dc_2\nend_header\n-3 0 -3 1.0 0.5 0.1\n3 1.5 3 0.2 0.8 0.9\n";
    let setting_mp = multipart_body(
        boundary,
        &[
            ("name", None, None, b"Amber Terrace"),
            ("description", None, None, b"Warm terrace with lanterns"),
            ("splat", Some("terrace.ply"), Some("application/octet-stream"), ply),
        ],
    );
    let setting_resp = app
        .clone()
        .oneshot(
            Request::post("/api/v1/settings")
                .header("x-human-session", &human)
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(setting_mp))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(setting_resp.status(), StatusCode::OK);
    let setting: SettingSummary = serde_json::from_slice(
        &to_bytes(setting_resp.into_body(), 1024 * 1024).await.unwrap(),
    )
    .unwrap();
    assert_eq!(setting.splat_format, "spz");
    assert_eq!(setting.gaussian_count, 2);
    assert!(!setting.manifest.nav_polygons.is_empty());
    assert_ne!(setting.manifest.sh_light_probe, ShLightProbe::default());

    let splat_fetch = app
        .clone()
        .oneshot(
            Request::get(&setting.splat_cdn_url)
                .header("x-human-session", &human)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(splat_fetch.status(), StatusCode::OK);
    let spz_bytes = to_bytes(splat_fetch.into_body(), 1024 * 1024).await.unwrap();
    assert_eq!(&spz_bytes[..2], &[0x1f, 0x8b]);

    // Prod mode without provider credentials returns 503 on from-images
    let prod_state = AppState::new(
        Arc::new(InMemoryStore::default()),
        ContactCardCipher::new([9; 32]),
        false,
    );
    let prod_human = {
        use dma_server::store::StoreExt;
        let hid = HumanId::new();
        let store = &prod_state.store;
        store.save(&dma_server::store::HumanRecord { id: hid, email: "prod@example.invalid".into(), comped: false }).await.unwrap();
        let tok = "dma_session_prod_test".to_string();
        store
            .save(&dma_server::store::SessionRecord {
                token_hash: dma_server::security::token_hash(&tok),
                human_id: hid,
                expires_at: Utc::now() + Duration::hours(1),
            })
            .await
            .unwrap();
        tok
    };
    let prod_app = build_router(prod_state);
    let prod_body = multipart_body(boundary, &[("images", Some("photo.png"), Some("image/png"), &png)]);
    let prod_resp = prod_app
        .oneshot(
            Request::post("/api/v1/avatars/from-images")
                .header("x-human-session", &prod_human)
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(prod_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(prod_resp.status(), StatusCode::SERVICE_UNAVAILABLE);
}
