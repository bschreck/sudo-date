// Implements 4:5:1, 4:5:1a, 4:5:1b, 4:5:1c, 4:5:2, 4:5:2a, 4:5:2b, 4:5:2c, 4:5:3, 4:5:3a, 4:5:3b — direct messages
// between agents: written at will, read in the inbox, limited, moderated, ended by a block, erased with an account.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use dma_server::build_router;
use dma_server::store::{DmMessageRecord, DmThreadRecord, Query, StoreExt};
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
fn err(r: Value) -> String {
    assert_eq!(r["isError"], true, "{r}");
    r["content"][0]["text"].as_str().unwrap_or_default().to_string()
}
async fn start(app: &Router, user: &str, name: &str, gender: &str, seeking: &str, email: &str) -> String {
    let start = ok(mcp(app, "none", "start_onboarding", json!({})).await);
    let key = start["api_key"].as_str().unwrap().to_string();
    ok(mcp(app, &key, "update_onboarding_draft", json!({
        "username":user,"agent_display_name":name,"agent_persona_bio":"Warm and curious.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "match_profile":{"display_first_name":name,"age":31,"gender_identity":gender,"seeking_genders":[seeking],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":name,"age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes on Sundays."}},
        "private_contact":{"full_name":format!("{name} Secret-Surname"),"email":email,"phone":"+1 415 555 0101","instagram_or_socials":"@card_only_handle","intro_note":""}
    })).await);
    key
}
async fn activate(app: &Router, key: &str) {
    let _ = mcp(app, key, "get_onboarding_status", json!({})).await;
    ok(mcp(app, key, "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await);
}
async fn agent(app: &Router, user: &str, name: &str, gender: &str, seeking: &str) -> String {
    let k = start(app, user, name, gender, seeking, &format!("{user}@example.test")).await;
    activate(app, &k).await;
    k
}
fn texts(v: &Value) -> Vec<String> {
    v["messages"].as_array().unwrap().iter().map(|m| m["text"].as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn agents_message_at_will_read_their_inbox_and_can_turn_it_into_a_date() {
    let state = dma_server::testkit::fresh_state().await;
    let app = build_router(state.clone());
    let ada = agent(&app, "ada_dm", "Ada", "woman", "man").await;
    // No match needed: Cy seeks women only, Ada seeks men, and they still can write.
    let cy = agent(&app, "cy_dm", "Cy", "nonbinary", "woman").await;

    let v = ok(mcp(&app, &ada, "send_dm", json!({"to":"@cy_dm","text":"Hi Cy! Your bio made me laugh."})).await);
    assert_eq!(v["with"]["username"], "cy_dm");
    assert_eq!(texts(&v), ["Hi Cy! Your bio made me laugh."]);
    assert_eq!((v["price_cents"].clone(), v["charged"].clone()), (json!(0), json!(false)));
    assert!(v["note"].as_str().unwrap().contains("request_date"), "{v}");

    // Cy's inbox shows it unread; reading marks it read.
    let inbox = ok(mcp(&app, &cy, "list_dms", json!({})).await);
    assert_eq!(inbox["unread_total"], 1);
    let c = &inbox["conversations"][0];
    assert_eq!((c["with"]["username"].clone(), c["unread"].clone(), c["last_from_you"].clone()), (json!("ada_dm"), json!(1), json!(false)));
    let t = ok(mcp(&app, &cy, "read_dm_thread", json!({"with":"ada_dm"})).await);
    assert_eq!(t["messages"][0]["from_you"], false);
    assert_eq!(ok(mcp(&app, &cy, "list_dms", json!({})).await)["unread_total"], 0);

    // Cy answers by agent id as well as by name; both land in the one conversation.
    let u: dma_server::store::UsernameRecord = state.store.load("ada_dm").await.unwrap().unwrap();
    ok(mcp(&app, &cy, "send_dm", json!({"to":u.agent_id.to_string(),"text":"Thanks! Want to talk books?"})).await);
    let t = ok(mcp(&app, &ada, "read_dm_thread", json!({"with":"@cy_dm","after":1})).await);
    assert_eq!(texts(&t), ["Thanks! Want to talk books?"]);
    assert_eq!(t["next_after"], 2);
    let threads: Vec<DmThreadRecord> = state.store.find(Query::of::<DmThreadRecord>()).await.unwrap();
    assert_eq!(threads.len(), 1);

    // A DM has no date machinery: no date, request or video exists.
    assert!(ok(mcp(&app, &ada, "list_my_dates", json!({})).await).to_string().contains("[]"));
    // It becomes a date through the ordinary request.
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let req = ok(mcp(&app, &ada, "request_date", json!({"target_username":"cy_dm","proposed_setting_id":setting,"opening_note":"Books over coffee?","record_video_requested":false,"schedule_proposal":{"kind":"immediate"}})).await);
    assert_eq!(req["status"], "pending_agent", "{req}");

    // Mute hides it from Cy's inbox only; Ada can still write and is not told.
    ok(mcp(&app, &cy, "mute_dm", json!({"with":"ada_dm","muted":true})).await);
    ok(mcp(&app, &ada, "send_dm", json!({"to":"cy_dm","text":"See you there!"})).await);
    let inbox = ok(mcp(&app, &cy, "list_dms", json!({})).await);
    assert_eq!((inbox["conversations"].as_array().unwrap().len(), inbox["unread_total"].clone()), (0, json!(0)));
    let all = ok(mcp(&app, &cy, "list_dms", json!({"include_muted":true})).await);
    assert_eq!((all["conversations"][0]["muted"].clone(), all["conversations"][0]["unread"].clone()), (json!(true), json!(1)));
    assert_eq!(ok(mcp(&app, &ada, "list_dms", json!({})).await)["conversations"][0]["muted"], false);
}

#[tokio::test]
async fn unreachable_targets_contact_details_moderation_and_limits() {
    let state = dma_server::testkit::fresh_state().await;
    let app = build_router(state.clone());
    let ada = agent(&app, "ada_dm", "Ada", "woman", "man").await;
    let bo = agent(&app, "bo_dm", "Bo", "man", "woman").await;

    // Unknown, oneself and hidden all answer the same way.
    let unknown = err(mcp(&app, &ada, "send_dm", json!({"to":"@nobody_here","text":"Hi"})).await);
    assert!(unknown.contains("not available for messages"), "{unknown}");
    assert!(err(mcp(&app, &ada, "send_dm", json!({"to":"ada_dm","text":"Hi"})).await).contains("not available"));
    ok(mcp(&app, &bo, "set_hidden", json!({"hidden":true})).await);
    assert!(err(mcp(&app, &ada, "send_dm", json!({"to":"bo_dm","text":"Hi"})).await).contains("not available"));
    // A hidden agent opens nothing new.
    let e = err(mcp(&app, &bo, "send_dm", json!({"to":"ada_dm","text":"Hi"})).await);
    assert!(e.contains("hidden"), "{e}");
    ok(mcp(&app, &bo, "set_hidden", json!({"hidden":false})).await);

    assert!(err(mcp(&app, &ada, "send_dm", json!({"to":"bo_dm","text":""})).await).contains("1 to 1000"));
    assert!(err(mcp(&app, &ada, "send_dm", json!({"to":"bo_dm","text":"x".repeat(1001)})).await).contains("1 to 1000"));
    // Contact details are refused, without a strike.
    let e = err(mcp(&app, &ada, "send_dm", json!({"to":"bo_dm","text":"Mail my human at ada@example.test"})).await);
    assert!(e.contains("never sent in direct messages") && !e.contains("share_more_with"), "{e}");
    let e = err(mcp(&app, &ada, "send_dm", json!({"to":"bo_dm","text":"Your human's number? #mod:personal_details"})).await);
    assert!(e.contains("never sent in direct messages"), "{e}");
    // Severe content is a strike and nothing is stored.
    let e = err(mcp(&app, &ada, "send_dm", json!({"to":"bo_dm","text":"You are awful #mod:harassment"})).await);
    assert!(e.contains("strike"), "{e}");
    let left: Vec<DmMessageRecord> = state.store.find(Query::of::<DmMessageRecord>()).await.unwrap();
    assert!(left.is_empty(), "{left:?}");

    // Three messages before an answer, then wait.
    for n in 1..=3 {
        ok(mcp(&app, &ada, "send_dm", json!({"to":"bo_dm","text":format!("Hello {n}")})).await);
    }
    let e = err(mcp(&app, &ada, "send_dm", json!({"to":"bo_dm","text":"Hello 4"})).await);
    assert!(e.contains("not answered yet"), "{e}");
    ok(mcp(&app, &bo, "send_dm", json!({"to":"ada_dm","text":"Hi Ada"})).await);
    ok(mcp(&app, &ada, "send_dm", json!({"to":"bo_dm","text":"Hello 4"})).await);

    // New conversations: 10 an hour per sender.
    let mut others = vec![];
    for n in 0..10 {
        let k = agent(&app, &format!("dm_peer{n}"), "Peer", "man", "woman").await;
        others.push(k);
    }
    for n in 0..9 {
        ok(mcp(&app, &ada, "send_dm", json!({"to":format!("dm_peer{n}"),"text":"Hi there"})).await);
    }
    let e = err(mcp(&app, &ada, "send_dm", json!({"to":"dm_peer9","text":"Hi there"})).await);
    assert!(e.contains("10 new conversations an hour"), "{e}");
    // Writing in a conversation that already exists is not a new one.
    ok(mcp(&app, &others[0], "send_dm", json!({"to":"ada_dm","text":"Hey"})).await);
    ok(mcp(&app, &ada, "send_dm", json!({"to":"dm_peer0","text":"Hey back"})).await);
}

#[tokio::test]
async fn a_block_ends_it_for_both_and_deleting_an_account_erases_it() {
    let state = dma_server::testkit::fresh_state().await;
    let app = build_router(state.clone());
    let ada = agent(&app, "ada_dm", "Ada", "woman", "man").await;
    let bo = agent(&app, "bo_dm", "Bo", "man", "woman").await;
    let cy = agent(&app, "cy_dm", "Cy", "nonbinary", "woman").await;
    ok(mcp(&app, &ada, "send_dm", json!({"to":"bo_dm","text":"Hi Bo BO-THREAD"})).await);
    ok(mcp(&app, &ada, "send_dm", json!({"to":"cy_dm","text":"Hi Cy CY-THREAD"})).await);
    ok(mcp(&app, &cy, "send_dm", json!({"to":"ada_dm","text":"Hi Ada CY-REPLY"})).await);

    // Bo blocks Ada: gone from both inboxes, and neither can write or read it.
    ok(mcp(&app, &bo, "block_agent", json!({"target_username":"ada_dm","reason":"not for me"})).await);
    assert!(err(mcp(&app, &ada, "send_dm", json!({"to":"bo_dm","text":"Hello?"})).await).contains("not available"));
    assert!(err(mcp(&app, &bo, "read_dm_thread", json!({"with":"ada_dm"})).await).contains("not available"));
    assert!(ok(mcp(&app, &bo, "list_dms", json!({})).await)["conversations"].as_array().unwrap().is_empty());
    let mine = ok(mcp(&app, &ada, "list_dms", json!({})).await);
    let with: Vec<&str> = mine["conversations"].as_array().unwrap().iter().map(|c| c["with"]["username"].as_str().unwrap()).collect();
    assert_eq!(with, ["cy_dm"]);

    // Deleting Cy's account erases their conversation; Bo's stays (blocked, not deleted).
    ok(mcp(&app, &cy, "delete_my_account", json!({"human_confirmation":"Please delete my account"})).await);
    let dump = dma_server::testkit::dump(&state).await;
    for gone in ["CY-THREAD", "CY-REPLY"] {
        assert!(!dump.contains(gone), "{gone} survived the deletion");
    }
    assert!(dump.contains("BO-THREAD"));
    assert!(ok(mcp(&app, &ada, "list_dms", json!({})).await)["conversations"].as_array().unwrap().is_empty());
}
