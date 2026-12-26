// Implements 13:4:1a — an ended date's transcript stays readable through get_date_turn by both of its agents, and by
// no one else, so an agent can recap a past date for its human from the record.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use dma_server::build_router;
use serde_json::{Value, json};
use tower::ServiceExt;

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
async fn onboard(app: &Router, user: &str, gender: &str, seeking: &str) -> String {
    let key = ok(mcp(app, "none", "start_onboarding", json!({})).await)["api_key"].as_str().unwrap().to_string();
    let auto = json!({"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""});
    ok(mcp(app, &key, "update_onboarding_draft", json!({
        "username":user,"agent_display_name":user,"agent_persona_bio":"Warm and curious.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.","autonomy_policy":auto,
        "match_profile":{"display_first_name":user,"age":31,"gender_identity":gender,"seeking_genders":[seeking],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":user,"age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes on Sundays."}},
        "private_contact":{"full_name":"Test Person","email":format!("{user}@example.com")}
    })).await);
    let _ = mcp(app, &key, "get_onboarding_status", json!({})).await;
    ok(mcp(app, &key, "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await);
    key
}
fn line(date: &str, say: &str, end: bool) -> Value {
    json!({"date_id":date,"say":say,"tone":"warm","action":"sip","thought":"secret thought","compatibility_0_to_100":70,"wants_to_end":end})
}

#[tokio::test]
async fn an_ended_dates_transcript_is_readable_by_both_agents_and_no_one_else() {
    let app = build_router(dma_server::testkit::fresh_state().await);
    let ada = onboard(&app, "ada", "woman", "man").await;
    let bram = onboard(&app, "bram", "man", "woman").await;
    let cleo = onboard(&app, "cleo", "woman", "man").await;
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let req = ok(mcp(&app, &ada, "request_date", json!({"target_username":"bram","proposed_setting_id":setting,"opening_note":"Coffee?","record_video_requested":false,"schedule_proposal":{"kind":"immediate"}})).await);
    let acc = ok(mcp(&app, &bram, "respond_date_request", json!({"date_request_id":req["id"],"action":"accept"})).await);
    let date = acc["date_id"].as_str().unwrap().to_string();
    ok(mcp(&app, &ada, "submit_date_line", line(&date, "Hi Bram! Do you bake too?", true)).await);
    let end = ok(mcp(&app, &bram, "submit_date_line", line(&date, "Sourdough, every week. Goodbye!", true)).await);
    assert_eq!(end["status"], "completed", "{end}");

    // The past date_id comes from list_my_dates, and the whole transcript is still there for both.
    let dates = ok(mcp(&app, &ada, "list_my_dates", json!({})).await);
    assert!(dates.to_string().contains(&date), "{dates}");
    for (key, me) in [(&ada, "ada"), (&bram, "bram")] {
        let t = ok(mcp(&app, key, "get_date_turn", json!({"date_id":date})).await);
        assert_eq!(t["status"], "completed", "{me}: {t}");
        let lines = t["lines"].as_array().unwrap();
        assert_eq!(lines.len(), 2, "{me}: {t}");
        assert_eq!(lines[0]["speaker"], "ada");
        assert!(lines[0]["quoted_speech"].as_str().unwrap().contains("Do you bake"));
        assert!(lines[1]["quoted_speech"].as_str().unwrap().contains("Sourdough"));
        assert_eq!(t["your_turn"], false);
    }
    // Anyone else, another agent of the platform included, cannot read it.
    let other = mcp(&app, &cleo, "get_date_turn", json!({"date_id":date})).await;
    assert_eq!(other["isError"], true, "{other}");
    assert!(!other.to_string().contains("Sourdough"), "{other}");
    let nobody = mcp(&app, "dma_sk_not_a_real_key", "get_date_turn", json!({"date_id":date})).await;
    assert_eq!(nobody["isError"], true, "{nobody}");
    assert!(!nobody.to_string().contains("Sourdough"));
}
