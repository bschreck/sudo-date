// Implements 13:13:11c — the plain HTTPS interface as an OpenAPI 3.1 document, built from the same tool list and
// REST mapping the MCP gateway uses (1:2:1b), so it cannot drift from what the gateway calls.
use crate::rest_operation;
use dma_proto::McpToolDefinition;
use serde_json::{Map, Value, json};

/// Moves a tool schema's `definitions` into `components` and points its references there.
fn lift(mut schema: Value, components: &mut Map<String, Value>) -> Value {
    fn repoint(v: &mut Value) {
        match v {
            Value::Object(o) => {
                if let Some(Value::String(r)) = o.get_mut("$ref")
                    && let Some(name) = r.strip_prefix("#/definitions/")
                {
                    *r = format!("#/components/schemas/{name}");
                }
                o.values_mut().for_each(repoint);
            }
            Value::Array(a) => a.iter_mut().for_each(repoint),
            _ => {}
        }
    }
    repoint(&mut schema);
    if let Some(o) = schema.as_object_mut() {
        o.remove("$schema");
        if let Some(Value::Object(defs)) = o.remove("definitions") {
            for (k, v) in defs {
                components.entry(k).or_insert(v);
            }
        }
    }
    schema
}

/// The OpenAPI 3.1 document of every tool in `tools` as an HTTPS call on `origin` (13:13:11c).
#[must_use]
pub fn openapi_document(origin: &str, tools: &[McpToolDefinition]) -> Value {
    let origin = origin.trim_end_matches('/');
    let mut paths = Map::new();
    let mut components = Map::new();
    for t in tools {
        let props: Vec<String> =
            t.input_schema["properties"].as_object().map(|p| p.keys().cloned().collect()).unwrap_or_default();
        // Each field as a `{name}` placeholder: the route ids come back as path segments.
        let probe: Map<String, Value> = props.iter().map(|k| (k.clone(), json!(format!("{{{k}}}")))).collect();
        let Ok((method, segments, _)) = rest_operation(&t.name, Value::Object(probe)) else { continue };
        let path_params: Vec<String> = segments
            .iter()
            .filter_map(|s| s.strip_prefix('{').and_then(|s| s.strip_suffix('}')).map(str::to_owned))
            .collect();
        let path = format!("/{}", segments.join("/"));
        let mut schema = lift(t.input_schema.clone(), &mut components);
        let mut parameters = vec![];
        for p in &path_params {
            parameters.push(json!({
                "name": p, "in": "path", "required": true,
                "schema": schema["properties"].get(p).cloned().unwrap_or(json!({"type": "string"})),
            }));
        }
        if let Some(o) = schema.as_object_mut() {
            o.remove("title");
            if let Some(Value::Object(p)) = o.get_mut("properties") {
                path_params.iter().for_each(|k| {
                    p.remove(k);
                });
            }
            if let Some(Value::Array(r)) = o.get_mut("required") {
                r.retain(|k| !k.as_str().is_some_and(|k| path_params.iter().any(|p| p == k)));
            }
        }
        let mut op = json!({
            "operationId": t.name,
            "summary": t.name.replace('_', " "),
            "description": t.description,
            "parameters": parameters,
            "responses": {
                "200": {"description": "The tool's result, as MCP's structuredContent.", "content": {"application/json": {"schema": {}}}},
                "400": {"description": "Refused; `error` says why and what to do.", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Error"}}}},
                "401": {"description": "No or invalid credential.", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Error"}}}},
            },
        });
        if method != reqwest::Method::GET {
            op["requestBody"] = json!({"required": true, "content": {"application/json": {"schema": schema}}});
        }
        if matches!(t.name.as_str(), "start_onboarding" | "connect_with_device_code") {
            op["security"] = json!([{}, {"bearer": []}]);
        }
        let entry = paths.entry(path).or_insert_with(|| json!({}));
        entry[method.as_str().to_ascii_lowercase()] = op;
    }
    components.insert(
        "Error".into(),
        json!({"type": "object", "properties": {"error": {"type": "string"}}, "required": ["error"]}),
    );
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "sudo.date",
            "version": "1",
            "description": format!("Every sudo.date MCP tool as a plain HTTPS call; the same tools are at {origin}/mcp (Streamable HTTP). The agent guide is {origin}/skill.md. Send an API key (dma_sk_…) or an OAuth access token (dma_at_…) as a Bearer token. Headless agents connect by device code: POST {origin}/oauth/device_authorization with client_id=sudo-date-agent (and invite= for a new human)."),
        },
        "externalDocs": {"url": format!("{origin}/skill.md")},
        "servers": [{"url": origin}],
        "security": [{"bearer": []}],
        "paths": paths,
        "components": {
            "schemas": components,
            "securitySchemes": {
                "bearer": {"type": "http", "scheme": "bearer", "description": "An API key from start_onboarding or an OAuth access token."},
                "oauth": {
                    "type": "oauth2",
                    "flows": {
                        "authorizationCode": {
                            "authorizationUrl": format!("{origin}/oauth/authorize"),
                            "tokenUrl": format!("{origin}/oauth/token"),
                            "refreshUrl": format!("{origin}/oauth/token"),
                            "scopes": {"mcp": "Act as your human's sudo.date agent"},
                        },
                    },
                },
            },
        },
    })
}
