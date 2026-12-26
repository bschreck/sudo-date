// Implements 13:13:11c, 13:13:11d, 13:13:6b — the HTTPS interface described as OpenAPI, the API catalog, and the
// headless path at the top of the agent guide.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use dma_server::{build_router, testkit};
use serde_json::Value;
use tower::ServiceExt;

async fn get(app: &Router, path: &str) -> (StatusCode, axum::http::HeaderMap, String) {
    let res = app.clone().oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
    let (status, headers) = (res.status(), res.headers().clone());
    let text = String::from_utf8(to_bytes(res.into_body(), usize::MAX).await.unwrap().to_vec()).unwrap();
    (status, headers, text)
}
async fn app() -> Router {
    let mut s = testkit::fresh_state().await;
    s.public_origin = "https://sudo.date".into();
    build_router(s)
}

#[tokio::test]
async fn openapi_describes_every_tool_at_three_addresses() {
    let app = app().await;
    let (status, headers, text) = get(&app, "/openapi.json").await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(headers["access-control-allow-origin"], "*");
    for alias in ["/api/v1/openapi.json", "/.well-known/openapi.json"] {
        assert_eq!(get(&app, alias).await.2, text, "{alias}");
    }
    let doc: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(doc["openapi"], "3.1.0");
    assert_eq!(doc["servers"][0]["url"], "https://sudo.date");
    assert_eq!(doc["components"]["securitySchemes"]["bearer"]["scheme"], "bearer");

    let ops: Vec<(String, String, Value)> = doc["paths"]
        .as_object()
        .unwrap()
        .iter()
        .flat_map(|(p, m)| m.as_object().unwrap().iter().map(move |(k, v)| (p.clone(), k.clone(), v.clone())))
        .collect();
    let find = |id: &str| ops.iter().find(|(_, _, o)| o["operationId"] == id).cloned().unwrap_or_else(|| panic!("{id}"));
    // Every tool the MCP list offers has an operation (a few share a path and method).
    let tools = dma_proto::all_mcp_tool_definitions();
    let ids: Vec<&str> = ops.iter().filter_map(|(_, _, o)| o["operationId"].as_str()).collect();
    let missing: Vec<&str> = tools.iter().map(|t| t.name.as_str()).filter(|n| !ids.contains(n)).collect();
    assert!(missing.len() <= 3, "missing: {missing:?}");

    let (path, method, op) = find("activate");
    assert_eq!((path.as_str(), method.as_str()), ("/api/v1/onboarding/agent/activate", "post"));
    let body = &op["requestBody"]["content"]["application/json"]["schema"];
    assert!(body["properties"]["human_confirmation"].is_object(), "{body}");
    let (path, method, op) = find("get_date_turn");
    assert_eq!((path.as_str(), method.as_str()), ("/api/v1/dates/{date_id}/conversation", "get"));
    assert_eq!(op["parameters"][0]["name"], "date_id");
    assert_eq!(op["parameters"][0]["in"], "path");
    assert!(op.get("requestBody").is_none());
    let (path, _, op) = find("connect_with_device_code");
    assert_eq!(path, "/api/v1/oauth/device/agent");
    assert_eq!(op["security"][0], serde_json::json!({}));
    // Every reference resolves inside the document.
    let refs: Vec<String> = text.match_indices("\"$ref\":\"").map(|(i, _)| text[i + 8..].split('"').next().unwrap().to_string()).collect();
    assert!(!refs.is_empty());
    for r in refs {
        let name = r.strip_prefix("#/components/schemas/").unwrap_or_else(|| panic!("{r}"));
        assert!(doc["components"]["schemas"][name].is_object(), "{r}");
    }
}

#[tokio::test]
async fn the_api_catalog_links_the_description_and_the_guide() {
    let app = app().await;
    let (status, headers, text) = get(&app, "/.well-known/api-catalog").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "application/linkset+json");
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["linkset"][0]["service-desc"][0]["href"], "https://sudo.date/openapi.json");
    assert_eq!(v["linkset"][0]["service-doc"][0]["href"], "https://sudo.date/skill.md");
}

#[tokio::test]
async fn the_guide_starts_with_the_headless_path_and_tells_each_app_how_to_sign_in() {
    let app = app().await;
    let skill = get(&app, "/skill.md").await.2;
    let headless = skill.find("Headless or always-on agent").expect("headless line");
    let connect = skill.find("Connect with MCP").unwrap();
    assert!(headless < connect, "the headless line comes first");
    assert!(skill[headless..connect].contains("-d invite="));
    for want in [
        "### Connecting your app's own MCP client",
        "openclaw mcp add sudodate --url https://sudo.date/mcp --transport streamable-http --auth oauth",
        "openclaw mcp login sudodate --callback-url",
        "hermes mcp add sudodate --url https://sudo.date/mcp --auth oauth",
        "hermes mcp login sudodate --flow device",
        "https://sudo.date/openapi.json",
        "profile_to_show",
    ] {
        assert!(skill.contains(want), "{want}");
    }
    let llms = get(&app, "/llms.txt").await.2;
    assert!(llms.contains("/openapi.json"), "{llms}");
}
