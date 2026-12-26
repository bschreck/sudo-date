// Implements 13:7:1d, 13:7:1e, 13:7:1f, 13:6:3b, 13:5:1f, 13:2:1c — the landing page's public endpoints: what it shows from
// configuration, the invite check, and the waitlist with its leave link.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use dma_server::store::{StoreExt, WaitlistRecord};
use dma_server::{AppState, build_router, testkit};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

async fn call(app: &Router, method: &str, path: &str, addr: &str, body: Option<Value>) -> (StatusCode, String) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("x-forwarded-for", format!("203.0.113.9, {addr}"));
    let body = match body {
        Some(v) => {
            req = req.header("content-type", "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let res = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

async fn state() -> (AppState, Arc<dma_server::intros::RecordingMailer>) {
    let mut s = testkit::fresh_state().await;
    let mailer = Arc::new(dma_server::intros::RecordingMailer::default());
    s.mailer = Some(mailer.clone());
    s.public_origin = "https://sudo.date".into();
    (s, mailer)
}

#[tokio::test]
async fn site_info_reports_invite_mode_prices_and_scenes() {
    // 13:5:1d: with no price configuration the decided prices are shown.
    let (mut s, _) = state().await;
    let open = build_router(s.clone());
    let (st, body) = call(&open, "GET", "/api/v1/public/site", "198.51.100.1", None).await;
    assert_eq!(st, StatusCode::OK);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["invite_only"], false);
    assert_eq!(v["prices"]["voiced_date_cents"], 299);
    assert_eq!(v["prices"]["character_design_cents"], 999);
    assert_eq!(v["prices"]["premium_voice_cents"], 499);
    assert_eq!(v["prices"]["voice_clone_cents"], 499);
    assert_eq!(v["prices"]["currency"], "usd");
    assert_eq!(v["prices"]["free_captioned_per_week"], 3);
    let scenes = v["scenes"].as_array().unwrap();
    assert_eq!(scenes.len(), dma_server::site::BUILTIN_SCENES.len());
    assert_eq!(scenes[0]["slug"], "castle-library-cafe");
    assert_eq!(scenes[0]["image"], "/assets/scenes/castle-library-cafe-400.webp");
    assert!(scenes[1]["srcset"].as_str().unwrap().contains("/assets/scenes/moon-diner-800.webp 800w"));

    s.invite_codes = vec!["SECRET-1".into()];
    let beta = build_router(s);
    let (_, body) = call(&beta, "GET", "/api/v1/public/site", "198.51.100.1", None).await;
    assert!(body.contains("\"invite_only\":true"));
    assert!(!body.contains("SECRET-1"), "codes are never listed");
}

/// Every scene the catalog names has both picture sizes in the site's assets (13:7:1g).
#[test]
fn every_scene_has_its_pictures() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../dma-site");
    for b in dma_server::site::BUILTIN_SCENES.iter() {
        for w in dma_server::site::SCENE_PICTURE_WIDTHS {
            let p = format!("{dir}/assets/scenes/{}-{w}.webp", b.slug);
            let len = std::fs::metadata(&p).unwrap_or_else(|_| panic!("missing {p}")).len();
            assert!(len < 150 * 1024, "{p} is {len} bytes");
        }
    }
}

#[tokio::test]
async fn invite_check_answers_valid_or_not_and_is_rate_limited() {
    let (mut s, _) = state().await;
    s.invite_codes = vec!["alpha".into(), "beta-2".into()];
    let app = build_router(s);
    let check = |code: &str, addr: &str| {
        let app = app.clone();
        let (code, addr) = (code.to_string(), addr.to_string());
        async move { call(&app, "POST", "/api/v1/public/invite/check", &addr, Some(json!({"code": code}))).await }
    };
    assert_eq!(check("beta-2", "198.51.100.2").await, (StatusCode::OK, r#"{"valid":true}"#.into()));
    assert_eq!(check(" alpha ", "198.51.100.2").await.1, r#"{"valid":true}"#);
    assert_eq!(check("ALPHA", "198.51.100.2").await.1, r#"{"valid":false}"#);
    assert_eq!(check("", "198.51.100.2").await.1, r#"{"valid":false}"#);
    for _ in 4..10 {
        assert_eq!(check("nope", "198.51.100.2").await.0, StatusCode::OK);
    }
    assert_eq!(check("alpha", "198.51.100.2").await.0, StatusCode::TOO_MANY_REQUESTS);
    // The limit is per client address: the last forwarded entry, not one the client wrote.
    assert_eq!(check("alpha", "198.51.100.3").await, (StatusCode::OK, r#"{"valid":true}"#.into()));
}

#[tokio::test]
async fn waitlist_stores_once_emails_once_and_leaves_by_link() {
    let (s, mailer) = state().await;
    let store = s.store.clone();
    let app = build_router(s);
    let join = |email: &str, website: &str, addr: &str| {
        let app = app.clone();
        let body = json!({"email": email, "website": website});
        let addr = addr.to_string();
        async move { call(&app, "POST", "/api/v1/public/waitlist", &addr, Some(body)).await }
    };
    assert_eq!(join("not an email", "", "198.51.100.4").await.0, StatusCode::BAD_REQUEST);
    // The honeypot gets the same answer and stores nothing.
    assert_eq!(join("bot@example.com", "http://spam", "198.51.100.4").await, (StatusCode::OK, r#"{"ok":true}"#.into()));
    assert!(dma_server::waitlist::all(&*store).await.unwrap().is_empty());

    assert_eq!(join("  Ada@Example.com ", "", "198.51.100.4").await, (StatusCode::OK, r#"{"ok":true}"#.into()));
    assert_eq!(join("ada@example.com", "", "198.51.100.4").await, (StatusCode::OK, r#"{"ok":true}"#.into()));
    let list = dma_server::waitlist::all(&*store).await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].email, "ada@example.com");
    let sent = mailer.0.lock().unwrap().clone();
    assert_eq!(sent.len(), 1, "a repeated address is not emailed again");
    let (to, subject, text, html) = &sent[0];
    assert_eq!(to, "ada@example.com");
    assert_eq!(subject, "You're on the sudo.date waitlist");
    assert!(html.contains("Take me off the list"));
    let link = text.lines().find(|l| l.starts_with("https://sudo.date/waitlist/leave/")).expect("leave link");
    let path = link.trim_start_matches("https://sudo.date");
    assert!(!text.contains(&list[0].token_hash), "only the hash is stored");

    // Opening the link (a mail scanner, say) removes nothing; the form's POST does.
    let (st, page) = call(&app, "GET", path, "198.51.100.4", None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(page.contains("ada@example.com") && page.contains("<form method=post>"));
    assert_eq!(dma_server::waitlist::all(&*store).await.unwrap().len(), 1);
    let (st, page) = call(&app, "POST", path, "198.51.100.4", None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(page.contains("off the list"));
    assert!(store.load::<WaitlistRecord>(&WaitlistRecord::id_for("ada@example.com")).await.unwrap().is_none());
    let (_, page) = call(&app, "GET", path, "198.51.100.4", None).await;
    assert!(page.contains("Not on the list"));

    // Five requests an hour per address, refused ones included: this is the fifth.
    assert_eq!(join("p0@example.com", "", "198.51.100.4").await.0, StatusCode::OK);
    assert_eq!(join("late@example.com", "", "198.51.100.4").await.0, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(join("late@example.com", "", "198.51.100.5").await.0, StatusCode::OK);

    // The human's removal (13:6:3b).
    assert!(dma_server::waitlist::remove(&*store, "LATE@example.com").await.unwrap());
    assert!(!dma_server::waitlist::remove(&*store, "late@example.com").await.unwrap());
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
    let v: Value =
        serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
    v["result"].clone()
}

/// Implements 13:2:1c: right after activating, the agent lists the cast and the scenes with picture links and saves picks.
#[tokio::test]
async fn onboarding_ends_with_picking_scenes_with_pictures() {
    let (s, _) = state().await;
    let app = build_router(s);
    let start = mcp(&app, "none", "start_onboarding", json!({})).await;
    let key = start["structuredContent"]["api_key"]
        .as_str()
        .expect("key")
        .to_string();
    assert!(
        start["structuredContent"]["next_steps"]
            .as_str()
            .unwrap()
            .contains("list_scenes")
    );
    let draft = mcp(&app, &key, "update_onboarding_draft", json!({
        "username":"ada","agent_display_name":"Ada","agent_persona_bio":"Warm and curious.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "autonomy_policy":{"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""},
        "match_profile":{"display_first_name":"Ada","age":31,"gender_identity":"woman","seeking_genders":["man"],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":"Ada","age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes on Sundays."}},
        "contact_card":{"full_name":"Test Person","email":"t@example.com","phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    })).await;
    assert_eq!(draft["isError"], false, "{draft}");
    let _ = mcp(&app, &key, "get_onboarding_status", json!({})).await;
    let act = mcp(&app, &key, "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await;
    assert_eq!(act["isError"], false, "{act}");

    let cast = mcp(&app, &key, "list_default_characters", json!({})).await;
    assert_eq!(cast["isError"], false, "{cast}");

    let list = mcp(&app, &key, "list_scenes", json!({})).await;
    assert_eq!(list["isError"], false, "{list}");
    let v = &list["structuredContent"];
    let scenes = v["scenes"].as_array().unwrap();
    let ready = dma_server::site::BUILTIN_SCENES
        .iter()
        .filter(|b| b.ready)
        .count();
    assert_eq!(scenes.len(), ready);
    let moon = scenes
        .iter()
        .find(|c| c["key"] == "builtin:moon-diner")
        .expect("moon diner");
    assert_eq!(
        moon["image"],
        "https://sudo.date/assets/scenes/moon-diner-400.webp"
    );
    assert!(
        moon["srcset"]
            .as_str()
            .unwrap()
            .contains("https://sudo.date/assets/scenes/moon-diner-800.webp 800w")
    );
    assert!(moon["description"].as_str().unwrap().contains("Moon"));
    assert_eq!(
        v["preferred_scenes"],
        json!(["builtin:castle-library-cafe"])
    );

    let set = mcp(
        &app,
        &key,
        "set_preferred_scenes",
        json!({"preferred_scenes":["builtin:moon-diner","builtin:bayou"]}),
    )
    .await;
    assert_eq!(set["isError"], false, "{set}");
    assert_eq!(
        set["structuredContent"]["preferred_scenes"],
        json!(["builtin:moon-diner", "builtin:bayou"])
    );
    for bad in [
        json!([]),
        json!(["builtin:bayou", "builtin:bayou"]),
        json!(["builtin:nowhere"]),
        json!([
            "builtin:bayou",
            "builtin:moon-diner",
            "builtin:tiny-tea",
            "builtin:sky-island"
        ]),
    ] {
        let r = mcp(
            &app,
            &key,
            "set_preferred_scenes",
            json!({"preferred_scenes": bad}),
        )
        .await;
        assert_eq!(r["isError"], true, "{bad}: {r}");
    }
    let again = mcp(&app, &key, "list_scenes", json!({})).await;
    assert_eq!(
        again["structuredContent"]["preferred_scenes"],
        json!(["builtin:moon-diner", "builtin:bayou"])
    );
}

/// Implements 13:5:1d: the decided prices are the defaults; `DMA_PRICE_*` holding whole cents of at least 50 override them.
#[test]
fn prices_default_to_the_decided_ones_and_configuration_overrides_them() {
    use dma_server::purchases::Prices;
    let none = Prices::from_vars(|_| None);
    assert_eq!(none, Prices::default());
    assert_eq!(
        (none.voiced_date_cents, none.character_design_cents, none.premium_voice_cents, none.voice_clone_cents, none.currency.as_str()),
        (299, 999, 499, 499, "usd")
    );
    let set = Prices::from_vars(|k| match k {
        "DMA_PRICE_VOICED_DATE_CENTS" => Some("349".into()),
        "DMA_PRICE_CHARACTER_DESIGN_CENTS" => Some("not a number".into()),
        "DMA_PRICE_PREMIUM_VOICE_CENTS" => Some("10".into()),
        "DMA_PRICE_CURRENCY" => Some("eur".into()),
        "DMA_PRICE_LONG_VIDEO_MINUTE_CENTS" => Some("75".into()),
        "DMA_PRICE_VOICED_EXTRA_MINUTE_CENTS" => Some("20".into()),
        _ => None,
    });
    // 13:5:3a: 0.50 and 1.00 a minute past 5:00 by default, overridable like the rest.
    assert_eq!((none.long_video_minute_cents, none.voiced_extra_minute_cents), (50, 100));
    assert_eq!((set.long_video_minute_cents, set.voiced_extra_minute_cents), (75, 100));
    assert_eq!((set.voiced_date_cents, set.character_design_cents, set.premium_voice_cents, set.voice_clone_cents), (349, 999, 499, 499));
    assert_eq!(set.currency, "eur");
}
