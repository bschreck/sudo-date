// Implements 13:7:11f (checks 13:7:11a, 13:7:11b, 13:7:11c, 13:7:11e) — the admin page's waitlist routes: an
// administrator lists, downloads and removes; everyone else, on every route and method, gets an unknown path's 404.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{HeaderMap, Request, StatusCode},
};
use chrono::{Duration, Utc};
use dma_server::admin::AdminList;
use dma_server::build_router;
use dma_server::store::{AgentRecord, SessionRecord, StoreExt, WaitlistRecord};
use serde_json::{Value, json};
use tower::ServiceExt;

async fn rpc(app: &Router, key: Option<&str>, body: Value) -> Value {
    let mut r = Request::post("/mcp").header("content-type", "application/json");
    if let Some(k) = key {
        r = r.header("authorization", format!("Bearer {k}"));
    }
    let res = app.clone().oneshot(r.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap()
}
async fn mcp(app: &Router, key: Option<&str>, tool: &str, args: Value) -> Value {
    let v = rpc(app, key, json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}})).await;
    assert!(v.get("result").is_some(), "{tool}: {v}");
    assert_eq!(v["result"]["isError"], false, "{v}");
    v["result"]["structuredContent"].clone()
}

#[derive(Default, Clone, Copy)]
struct Caller<'a> {
    session: Option<&'a str>,
    cookie: Option<&'a str>,
    bearer: Option<&'a str>,
}

async fn call(app: &Router, method: &str, path: &str, c: Caller<'_>, body: &str) -> (StatusCode, HeaderMap, String) {
    let mut r = Request::builder().method(method).uri(path).header("content-type", "application/json");
    if let Some(s) = c.session {
        r = r.header("x-human-session", s);
    }
    if let Some(s) = c.cookie {
        r = r.header("cookie", format!("theme=dark; dma_session={s}"));
    }
    if let Some(b) = c.bearer {
        r = r.header("authorization", format!("Bearer {b}"));
    }
    let res = app.clone().oneshot(r.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    let (status, headers) = (res.status(), res.headers().clone());
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (status, headers, String::from_utf8_lossy(&bytes).into())
}

async fn onboard(app: &Router, user: &str) -> String {
    let start = mcp(app, None, "start_onboarding", json!({})).await;
    let key = start["api_key"].as_str().unwrap().to_string();
    mcp(app, Some(&key), "update_onboarding_draft", json!({
        "username":user,"agent_display_name":format!("{user} agent"),"agent_persona_bio":"Warm.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "autonomy_policy":{"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous",
            "extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""},
        "match_profile":{"display_first_name":"Theo","age":31,"gender_identity":"man","seeking_genders":["woman"],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":"Theo","age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes."}},
        "contact_card":{"full_name":"Test Person","email":format!("{user}@example.com"),"phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    })).await;
    let _ = mcp(app, Some(&key), "get_onboarding_status", json!({})).await;
    mcp(app, Some(&key), "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await;
    key
}
async fn login(app: &Router, key: &str) -> String {
    let link = mcp(app, Some(key), "get_account_link", json!({})).await;
    let token = link["url"].as_str().unwrap().split("#login=").nth(1).unwrap().to_string();
    let (st, _, s) = call(app, "POST", "/api/v1/site/login", Caller::default(), &json!({"token": token}).to_string()).await;
    assert_eq!(st, StatusCode::OK, "{s}");
    serde_json::from_str::<Value>(&s).unwrap()["session_token"].as_str().unwrap().to_string()
}

const ROUTES: [&str; 3] =
    ["/api/v1/site/admin/waitlist", "/api/v1/site/admin/waitlist.csv", "/api/v1/site/admin/waitlist/remove"];

#[tokio::test]
async fn only_an_administrator_sees_lists_downloads_and_removes() {
    let state = dma_server::testkit::fresh_state().await;
    let plain = build_router(state.clone());
    let admin_key = onboard(&plain, "boss_agent").await;
    let other_key = onboard(&plain, "guest_agent").await;
    let admin_session = login(&plain, &admin_key).await;
    let other_session = login(&plain, &other_key).await;
    let me = mcp(&plain, Some(&admin_key), "get_my_profile", json!({})).await;
    let agent_id = me["agent"]["agent_id"].as_str().unwrap().to_string();
    let admin_human = state.store.load::<AgentRecord>(&agent_id).await.unwrap().unwrap().human;

    // An expired session of the administrator.
    let expired = "dma_session_expired_for_the_test";
    state
        .store
        .save(&SessionRecord {
            token_hash: dma_server::security::token_hash(expired),
            human_id: admin_human,
            expires_at: Utc::now() - Duration::minutes(1),
        })
        .await
        .unwrap();

    let now = Utc::now();
    for (email, days) in [("old@example.com", 9), ("middle@example.com", 3), ("new@example.com", 0)] {
        state
            .store
            .save(&WaitlistRecord { email: email.into(), token_hash: format!("leave-{email}"), created_at: now - Duration::days(days) })
            .await
            .unwrap();
    }

    let mut admin_state = state.clone();
    admin_state.admins = AdminList::of([admin_human]);
    let app = build_router(admin_state);
    let origin = state.public_origin.trim_end_matches('/').to_string();

    // 13:7:11a: everyone else gets exactly the unknown path's 404, whatever the route, method or body.
    let strangers: Vec<(&str, &Router, Caller)> = vec![
        ("signed out", &app, Caller::default()),
        ("bogus session", &app, Caller { session: Some("dma_session_nope"), ..Default::default() }),
        ("expired admin session", &app, Caller { session: Some(expired), ..Default::default() }),
        ("signed-in non-admin", &app, Caller { session: Some(&other_session), ..Default::default() }),
        ("non-admin cookie", &app, Caller { cookie: Some(&other_session), ..Default::default() }),
        ("admin's agent key", &app, Caller { bearer: Some(&admin_key), ..Default::default() }),
        ("admin session with a bearer", &app, Caller { session: Some(&admin_session), bearer: Some(&admin_key), ..Default::default() }),
        ("admin on a server with no admins", &plain, Caller { session: Some(&admin_session), ..Default::default() }),
    ];
    for path in ROUTES {
        let expected = json!({"error": format!("no such API endpoint: {path}"), "hint": dma_server::api_hint(&origin, path)});
        for (who, router, c) in &strangers {
            for method in ["GET", "POST", "PUT", "DELETE", "PATCH"] {
                for body in ["", "{\"email\":\"old@example.com\"}", "not json"] {
                    let (st, _, b) = call(router, method, path, *c, body).await;
                    assert_eq!(st, StatusCode::NOT_FOUND, "{who} {method} {path}: {b}");
                    assert_eq!(serde_json::from_str::<Value>(&b).unwrap(), expected, "{who} {method} {path}");
                }
            }
        }
    }
    // Nothing was removed by any of that.
    assert_eq!(dma_server::waitlist::all(&*state.store).await.unwrap().len(), 3);

    // 13:7:11b: the administrator's list, newest first, never cached.
    let admin = Caller { session: Some(&admin_session), ..Default::default() };
    let (st, h, b) = call(&app, "GET", ROUTES[0], admin, "").await;
    assert_eq!(st, StatusCode::OK, "{b}");
    assert_eq!(h["cache-control"], "no-store");
    let v: Value = serde_json::from_str(&b).unwrap();
    assert_eq!(v["count"], 3);
    let emails: Vec<&str> = v["entries"].as_array().unwrap().iter().map(|e| e["email"].as_str().unwrap()).collect();
    assert_eq!(emails, ["new@example.com", "middle@example.com", "old@example.com"]);
    assert!(v["entries"][0]["joined_at"].as_str().is_some());
    // The cookie the server sets at sign-in works too.
    let (st, _, _) = call(&app, "GET", ROUTES[0], Caller { cookie: Some(&admin_session), ..Default::default() }, "").await;
    assert_eq!(st, StatusCode::OK);
    // Another method answers 405, to the administrator only.
    let (st, _, _) = call(&app, "PUT", ROUTES[0], admin, "").await;
    assert_eq!(st, StatusCode::METHOD_NOT_ALLOWED);
    let (st, _, _) = call(&app, "GET", ROUTES[2], admin, "").await;
    assert_eq!(st, StatusCode::METHOD_NOT_ALLOWED);

    // 13:7:11b, 13:7:11c: the file.
    let (st, h, b) = call(&app, "GET", ROUTES[1], admin, "").await;
    assert_eq!(st, StatusCode::OK, "{b}");
    assert_eq!(h["content-type"], "text/csv; charset=utf-8");
    assert_eq!(h["cache-control"], "no-store");
    let cd = h["content-disposition"].to_str().unwrap();
    assert_eq!(cd, format!("attachment; filename=\"sudo-date-waitlist-{}.csv\"", Utc::now().format("%Y-%m-%d")));
    let lines: Vec<&str> = b.split("\r\n").collect();
    assert_eq!(lines[0], "email,joined_at_utc");
    assert!(lines[1].starts_with("new@example.com,") && lines[1].ends_with('Z'), "{b}");
    assert!(lines[3].starts_with("old@example.com,"), "{b}");
    assert_eq!(lines.len(), 5, "three entries and the final CRLF: {b:?}");

    // 13:7:11b: removal through the CLI's path; a bad body is a 400 for the administrator.
    let (st, _, _) = call(&app, "POST", ROUTES[2], admin, "not json").await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, h, b) = call(&app, "POST", ROUTES[2], admin, "{\"email\":\" Middle@Example.com \"}").await;
    assert_eq!(st, StatusCode::OK, "{b}");
    assert_eq!(h["cache-control"], "no-store");
    assert_eq!(serde_json::from_str::<Value>(&b).unwrap(), json!({"removed": true, "count": 2}));
    let (_, _, b) = call(&app, "POST", ROUTES[2], admin, "{\"email\":\"middle@example.com\"}").await;
    assert_eq!(serde_json::from_str::<Value>(&b).unwrap(), json!({"removed": false, "count": 2}));
    let left: Vec<String> = dma_server::waitlist::all(&*state.store).await.unwrap().into_iter().map(|r| r.email).collect();
    assert_eq!(left, ["old@example.com", "new@example.com"]);

    // 13:7:11e: the account page learns it is an administrator; nobody else sees the field.
    let (st, _, b) = call(&app, "GET", "/api/v1/site/account", admin, "").await;
    assert_eq!(st, StatusCode::OK, "{b}");
    assert_eq!(serde_json::from_str::<Value>(&b).unwrap()["admin"], true);
    let (st, _, b) = call(&app, "GET", "/api/v1/site/account", Caller { session: Some(&other_session), ..Default::default() }, "").await;
    assert_eq!(st, StatusCode::OK, "{b}");
    assert!(serde_json::from_str::<Value>(&b).unwrap().get("admin").is_none(), "{b}");
}
