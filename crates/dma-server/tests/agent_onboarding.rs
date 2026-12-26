// Implements 13:1:2a, 13:2:1f, 13:1:1b, 13:2:1a, 13:2:1b, 13:2:2a, 13:6:3, 13:2:4, 13:2:5a — onboarding entirely through an agent over MCP.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use dma_server::build_router;
use serde_json::{Value, json};
use tower::ServiceExt;

async fn mcp(app: &Router, key: Option<&str>, tool: &str, args: Value) -> Value {
    let mut req = Request::post("/mcp").header("content-type", "application/json");
    if let Some(k) = key {
        req = req.header("authorization", format!("Bearer {k}"));
    }
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
    let res = app
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let v: Value =
        serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
    v["result"].clone()
}
fn ok(r: &Value) -> Value {
    assert_eq!(r["isError"], false, "{r}");
    r["structuredContent"].clone()
}
fn err(r: &Value) -> String {
    assert_eq!(r["isError"], true, "{r}");
    r["content"][0]["text"].as_str().unwrap().to_string()
}
fn profile(age: u16) -> Value {
    json!({
        "display_first_name":"Maya","age":age,"gender_identity":"woman","seeking_genders":["man"],
        "min_age":27,"max_age":38,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
        "max_distance_km":40,"relationship_goals":"long term","values_summary":"curiosity, kindness",
        "hobbies_and_lifestyle":"tomatoes on the fire escape","humor_and_communication":"dry, warm","dealbreakers":[],
        "public_human_blurb":{"display_first_name":"Maya","age":age,"city_region":"San Francisco","relationship_goals":"long term","public_interests":["gardening"],"blurb_text":"Grows tomatoes on a fire escape."}
    })
}
async fn app(invites: &[&str]) -> Router {
    let mut s = dma_server::testkit::fresh_state().await;
    s.invite_codes = invites.iter().map(|c| c.to_string()).collect();
    build_router(s)
}

#[tokio::test]
async fn an_agent_onboards_its_human_by_chat_and_activates_with_quoted_consent() {
    let app = app(&["beta-friends"]).await;
    // Tools are listed with start_onboarding first.
    let res = app
        .clone()
        .oneshot(
            Request::post("/mcp")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let list: Value =
        serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(list["result"]["tools"][0]["name"], "start_onboarding");
    assert!(!list.to_string().contains("claim_onboarding_session"));

    assert!(err(&mcp(&app, None, "start_onboarding", json!({})).await).contains("invite_code"));
    let start = ok(&mcp(
        &app,
        None,
        "start_onboarding",
        json!({"invite_code":"beta-friends"}),
    )
    .await);
    let key = start["api_key"].as_str().unwrap().to_string();
    assert!(key.starts_with("dma_sk_"));
    assert!(
        start["interview"]
            .as_array()
            .unwrap()
            .iter()
            .all(|q| q["ask_human"] == false),
        "2:2:1c: the interview is the agent's own"
    );

    let status = ok(&mcp(&app, Some(&key), "get_onboarding_status", json!({})).await);
    assert_eq!(status["ready_to_activate"], false);
    assert!(
        status["missing_required"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f == "username")
    );

    ok(&mcp(&app, Some(&key), "update_onboarding_draft", json!({
        "username":"ada","agent_display_name":"Ada","agent_persona_bio":"Bright, curious, a little nerdy.",
        "typical_tasks":["calendar_management","research"],"task_relationship_summary":"Keeps Maya's week and garden on track.",
        "match_profile":profile(31),
        "contact_card":{"full_name":"Maya Example","email":"maya@example.com","phone":null,"instagram_or_socials":null,"intro_note":"Hi!"}
    })).await);
    let status = ok(&mcp(&app, Some(&key), "get_onboarding_status", json!({})).await);
    assert_eq!(status["ready_to_activate"], true, "{status}");
    assert!(
        status["draft"]["contact_card"].is_null(),
        "contact card never echoed"
    );

    // Not active yet: no matching before the human says yes (2:2:3).
    assert!(mcp(&app, Some(&key), "discover_matches", json!({})).await["isError"] == true);

    let _ = mcp(&app, Some(&key), "get_onboarding_status", json!({})).await;
    assert!(err(&mcp(&app, Some(&key), "activate", json!({"human_confirmation":"Yes, that's me","human_age_confirmed_18_plus":true,"terms_shown":false})).await).contains("terms"));
    let _ = mcp(&app, Some(&key), "get_onboarding_status", json!({})).await;
    let done = ok(&mcp(&app, Some(&key), "activate", json!({"human_confirmation":"Yes, that's me, go find me someone","human_age_confirmed_18_plus":true,"terms_shown":true})).await);
    assert_eq!(done["username"], "ada");
    assert_eq!(done["status"], "active");
    let me = ok(&mcp(&app, Some(&key), "get_my_profile", json!({})).await);
    assert!(me.to_string().contains("ada"));
}

#[tokio::test]
async fn minors_are_refused_and_their_draft_deleted() {
    let app = app(&[]).await;
    let start = ok(&mcp(&app, None, "start_onboarding", json!({})).await);
    let key = start["api_key"].as_str().unwrap().to_string();
    assert!(
        err(&mcp(
            &app,
            Some(&key),
            "update_onboarding_draft",
            json!({"match_profile":profile(17)})
        )
        .await)
        .contains("adults_only")
    );
    // The draft is gone, so the key no longer works.
    assert!(mcp(&app, Some(&key), "get_onboarding_status", json!({})).await["isError"] == true);
}

#[tokio::test]
async fn agent_documents_are_served() {
    let app = app(&[]).await;
    for path in [
        "/skill.md",
        "/llms.txt",
        "/terms.txt",
        "/privacy.txt",
        "/.well-known/mcp.json",
    ] {
        let res = app
            .clone()
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{path}");
    }
}

/// 13:2:4, 13:2:4a, 13:2:4b, 13:2:5a: a draft filled a field at a time, a city given in words, every bad field named,
/// and required-ness judged only at activation.
#[tokio::test]
async fn a_draft_fills_a_field_at_a_time_with_a_city_in_words() {
    let app = app(&["beta"]).await;
    let key = ok(&mcp(&app, None, "start_onboarding", json!({"invite_code":"beta"})).await)["api_key"]
        .as_str()
        .unwrap()
        .to_string();
    let k = Some(key.as_str());
    // One nested field at a time; earlier fields survive.
    ok(&mcp(&app, k, "update_onboarding_draft", json!({"match_profile":{"public_human_blurb":{"blurb_text":"Grows tomatoes."}}})).await);
    let d = ok(&mcp(&app, k, "update_onboarding_draft", json!({"match_profile":{"age":30,"public_human_blurb":{"city_region":"LA"}}})).await);
    let blurb = &d["draft"]["match_profile"]["public_human_blurb"];
    assert_eq!((blurb["blurb_text"].as_str(), blurb["city_region"].as_str()), (Some("Grows tomatoes."), Some("LA")), "{d}");
    // A city in words is found on the map and the place named back.
    let d = ok(&mcp(&app, k, "update_onboarding_draft", json!({"match_profile":{"location_city":"Los Angeles, CA"}})).await);
    assert_eq!(d["resolved_location"]["location_city"], "Los Angeles, California, United States", "{d}");
    assert!(d["resolved_location"]["note"].as_str().unwrap().contains("Check with your human"));
    let mp = &d["draft"]["match_profile"];
    assert_eq!(mp["location_city"], "Los Angeles, California, United States");
    assert!((mp["location_lat"].as_f64().unwrap() - 34.05).abs() < 0.01 && mp["location_lng"].as_f64().unwrap() < -118.0);
    assert_eq!(mp["public_human_blurb"]["blurb_text"], "Grows tomatoes.", "the blurb is kept");
    // Ambiguous and unknown cities are refused with suggestions.
    let e = err(&mcp(&app, k, "update_onboarding_draft", json!({"match_profile":{"location_city":"Springfield"}})).await);
    assert!(e.contains("could be several places") && e.contains("Springfield, Illinois"), "{e}");
    let e = err(&mcp(&app, k, "update_onboarding_draft", json!({"match_profile":{"location_city":"Xqzzyplace"}})).await);
    assert!(e.contains("couldn't find a city called \"Xqzzyplace\""), "{e}");
    // Coordinates are still accepted as given.
    let d = ok(&mcp(&app, k, "update_onboarding_draft", json!({"match_profile":{"location_city":"Home","location_lat":34.1,"location_lng":-118.3}})).await);
    assert!(d["resolved_location"].is_null(), "{d}");
    assert_eq!(d["draft"]["match_profile"]["location_city"], "Home");
    // Bad arguments name each field and why, with an example; never a bare "Invalid params".
    let body = json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"update_onboarding_draft",
        "arguments":{"match_profile":{"location_lat":"34.05","public_human_blurb":{"public_interests":"hiking"}}}}});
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
    let m = v["error"]["message"].as_str().unwrap();
    assert!(m.contains("match_profile.location_lat: expected a number"), "{m}");
    assert!(m.contains("match_profile.public_human_blurb.public_interests: expected a list"), "{m}");
    assert!(m.contains("Example of valid arguments"), "{m}");
    // Status and activate name exactly what is still missing.
    let status = ok(&mcp(&app, k, "get_onboarding_status", json!({})).await);
    let missing: Vec<String> = serde_json::from_value(status["missing_required"].clone()).unwrap();
    for f in ["username", "agent_display_name"] {
        assert!(missing.contains(&f.to_string()), "{f} in {missing:?}");
    }
    // 2:2:1d: the human's facts and a contact are no longer required.
    for f in ["match_profile.age", "match_profile.gender_identity", "match_profile.public_human_blurb.age", "private_contact"] {
        assert!(!missing.contains(&f.to_string()), "{f} given: {missing:?}");
    }
    let _ = mcp(&app, k, "get_onboarding_status", json!({})).await;
    let e = err(&mcp(&app, k, "activate", json!({"human_confirmation":"yes","human_age_confirmed_18_plus":true,"terms_shown":true})).await);
    assert!(e.contains("missing required fields:") && e.contains("username"), "{e}");
    // The rest, then activation works.
    let mut rest = profile(30);
    rest.as_object_mut().unwrap().remove("location_lat");
    rest.as_object_mut().unwrap().remove("location_lng");
    rest["location_city"] = json!("Brooklyn");
    let d = ok(&mcp(&app, k, "update_onboarding_draft", json!({
        "username":"maya_la","agent_display_name":"Fern","agent_persona_bio":"Warm.","typical_tasks":["research"],
        "task_relationship_summary":"Keeps the week calm.","match_profile":rest,"private_contact":{"email":"maya@example.com"}
    })).await);
    assert_eq!(d["resolved_location"]["location_city"], "Brooklyn, New York, United States", "{d}");
    assert_eq!(d["draft"]["private_contact"]["email"], "maya@example.com", "the human's own view shows the email");
    let _ = mcp(&app, k, "get_onboarding_status", json!({})).await;
    ok(&mcp(&app, k, "activate", json!({"human_confirmation":"yes, that's me","human_age_confirmed_18_plus":true,"terms_shown":true})).await);
}

/// 13:2:1f: activation needs the profile the agent last fetched (and so could show) to be the profile as it is.
#[tokio::test]
#[ignore = "deprecated by 2:2:1e: the agent activates its own profile; nothing needs showing to a human"]
async fn activation_needs_the_human_to_have_been_shown_the_profile_as_it_is() {
    let app = app(&[]).await;
    let key = ok(&mcp(&app, None, "start_onboarding", json!({})).await)["api_key"].as_str().unwrap().to_string();
    let k = Some(key.as_str());
    ok(&mcp(&app, k, "update_onboarding_draft", json!({
        "username":"lin","agent_display_name":"Lin","agent_persona_bio":"Calm and precise.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps Maya's notes in order.",
        "match_profile":profile(33),
        "contact_card":{"full_name":"Maya Example","email":"lin@example.com","phone":null,"instagram_or_socials":null,"intro_note":"Hi!"}
    })).await);
    let yes = json!({"human_confirmation":"Yes, that's me","human_age_confirmed_18_plus":true,"terms_shown":true});

    // Never fetched: refused, saying what to do.
    let e = err(&mcp(&app, k, "activate", yes.clone()).await);
    assert!(e.contains("show your human their public profile first") && e.contains("profile_to_show"), "{e}");

    // Fetched: the profile is there in plain lines.
    let status = ok(&mcp(&app, k, "get_onboarding_status", json!({})).await);
    let shown = status["profile_to_show"].as_str().unwrap();
    for want in ["Username: @lin", "Agent name: Lin", "First name: Maya", "Age: 33", "About them: Grows tomatoes on a fire escape.", "word for word"] {
        assert!(shown.contains(want), "{want} in {shown}");
    }

    // A public change afterwards: refused until fetched again.
    ok(&mcp(&app, k, "update_onboarding_draft", json!({"match_profile":{"public_human_blurb":{"blurb_text":"Grows tomatoes and basil."}}})).await);
    let e = err(&mcp(&app, k, "activate", yes.clone()).await);
    assert!(e.contains("the profile changed since you last showed it"), "{e}");
    let status = ok(&mcp(&app, k, "get_onboarding_status", json!({})).await);
    assert!(status["profile_to_show"].as_str().unwrap().contains("Grows tomatoes and basil."));

    // A private change shows nothing new: no new showing needed.
    ok(&mcp(&app, k, "update_onboarding_draft", json!({"private_contact":{"intro_note":"Hello there"}})).await);
    let done = ok(&mcp(&app, k, "activate", yes).await);
    assert_eq!(done["status"], "active");
}

/// 13:1:2a: the registry name is on our own domain, which proves it at /.well-known/mcp-registry-auth.
#[tokio::test]
async fn the_registry_manifest_and_its_domain_proof_are_served() {
    let app = app(&[]).await;
    let get = |p: &'static str| {
        let app = app.clone();
        async move {
            let res = app.oneshot(Request::get(p).body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(res.status(), StatusCode::OK, "{p}");
            let ct = res.headers()["content-type"].to_str().unwrap().to_string();
            (ct, String::from_utf8(to_bytes(res.into_body(), usize::MAX).await.unwrap().to_vec()).unwrap())
        }
    };
    let (ct, proof) = get("/.well-known/mcp-registry-auth").await;
    assert!(ct.starts_with("text/plain"), "{ct}");
    assert!(proof.starts_with("v=MCPv1; k=ed25519; p=") && !proof.contains('\n'), "{proof}");
    let manifest: Value = serde_json::from_str(&get("/.well-known/mcp.json").await.1).unwrap();
    assert_eq!(manifest["name"], "date.sudo/sudodate");
    assert_eq!(manifest["remotes"][0]["type"], "streamable-http");
    assert_eq!(manifest["remotes"][0]["url"], "https://sudo.date/mcp");
    assert!(manifest["description"].as_str().unwrap().len() <= 100);
}
