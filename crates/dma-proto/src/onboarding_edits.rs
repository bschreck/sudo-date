// Implements 13:2:7g, 2:3:1a. Exercise the schemas advertised to MCP clients during the service build.
use crate::*;
use serde_json::Value;

fn properties<'a>(root: &'a Value, field: &'a Value) -> &'a serde_json::Map<String, Value> {
    let mut node = field;
    loop {
        if let Some(path) = node["$ref"].as_str() {
            node = root
                .pointer(path.strip_prefix('#').unwrap())
                .expect("schema reference");
        } else if let Some(parts) = node["allOf"].as_array() {
            // Schemars wraps a documented reference in a single-element allOf.
            assert_eq!(parts.len(), 1, "review combined onboarding schema");
            node = &parts[0];
        } else if let Some(choices) = node["anyOf"].as_array() {
            node = choices.iter().find(|v| v["type"] != "null").unwrap();
        } else {
            return node["properties"]
                .as_object()
                .expect("expected an object schema");
        }
    }
}

fn check(tools: &[McpToolDefinition]) {
    let schema = |name: &str| {
        &tools
            .iter()
            .find(|t| t.name == name)
            .unwrap_or_else(|| panic!("Missing agent tool {name}"))
            .input_schema
    };
    let draft = schema("update_onboarding_draft");
    let activate = schema("activate");
    let account = serde_json::to_value(schemars::schema_for!(AccountPreferencesPatch)).unwrap();
    let profile = schema("update_profile");
    let changes = properties(profile, &profile["properties"]["changes"]);
    let me = serde_json::to_value(schemars::schema_for!(AgentSelfContext)).unwrap();
    let mut pending = vec![
        ("draft", draft, draft),
        ("activate", activate, activate),
        ("account", &account, &account),
    ];
    while let Some((group, root, object)) = pending.pop() {
        for (k, field) in properties(root, object) {
            let key = k.as_str();
            let (tool, target) = match (group, key) {
                // Activation records, never editable preferences (13:2:7a).
                (
                    "activate",
                    "human_confirmation" | "terms_shown" | "human_age_confirmed_18_plus" | "accept_terms",
                ) => continue,
                // 2:3:1a: the free-form public profile.
                ("draft", "about" | "fields" | "tags") => ("update_public_profile", key),
                // Retired fields and coordinates derived from the editable city (13:2:7a,g).
                ("draft", "avatar_id" | "favorite_setting_ids")
                | ("voice_config", "stability" | "similarity_boost" | "style" | "enabled")
                | ("private_contact", "instagram_or_socials" | "intro_note")
                | ("match_profile", "location_lat" | "location_lng") => continue,
                (
                    "draft",
                    "match_profile" | "voice_config" | "autonomy_policy" | "private_contact",
                )
                | ("match_profile", "public_human_blurb") => {
                    pending.push((key, root, field));
                    continue;
                }
                ("activate" | "account", "direct_only" | "allow_vibe_check_sharing") => {
                    assert!(
                        properties(&me, &me).contains_key(key),
                        "Missing get_my_profile.{key}"
                    );
                    ("update_autonomy", key)
                }
                ("account", "hidden") => ("set_hidden", key),
                ("account", "public_dates") => ("set_public_dates", "enabled"),
                ("account", "character_id") => ("use_my_character", key),
                ("account", "preferred_scenes") => ("set_preferred_scenes", key),
                ("account" | "voice_config", "voice_id") => ("choose_voice", key),
                ("draft", "username") => ("change_username", key),
                ("autonomy_policy", _) => ("update_autonomy", key),
                ("private_contact", _) => ("update_contact", key),
                ("match_profile" | "public_human_blurb", "age") => ("update_profile", key),
                ("draft" | "match_profile" | "public_human_blurb", _) => {
                    assert!(
                        changes.contains_key(key),
                        "13:2:7g: {group}.{key} needs update_profile.changes.{key}"
                    );
                    continue;
                }
                _ => panic!(
                    "13:2:7g: map {group}.{key} to an active-agent edit tool or document an exception"
                ),
            };
            let edit = schema(tool);
            assert!(
                properties(edit, edit).contains_key(target),
                "13:2:7g: {group}.{key} needs {tool}.{target}"
            );
        }
    }
}

#[test]
fn onboarding_edits_cover_live_inputs() {
    check(&all_mcp_tool_definitions());
}

#[test]
#[should_panic(expected = "needs update_autonomy.direct_only")]
fn onboarding_edits_reject_missing_edit() {
    let mut tools = all_mcp_tool_definitions();
    let edit = tools
        .iter_mut()
        .find(|t| t.name == "update_autonomy")
        .unwrap();
    edit.input_schema["properties"]
        .as_object_mut()
        .unwrap()
        .remove("direct_only");
    check(&tools);
}

#[test]
#[should_panic(expected = "map activate.new_preference")]
fn onboarding_edits_reject_unmapped_activation_preference() {
    let mut tools = all_mcp_tool_definitions();
    let activate = tools.iter_mut().find(|t| t.name == "activate").unwrap();
    activate.input_schema["properties"]["new_preference"] = serde_json::json!({"type":"boolean"});
    check(&tools);
}
