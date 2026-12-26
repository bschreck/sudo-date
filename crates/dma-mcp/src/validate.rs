// Implements 14:2:1h, 14:2:1i, 14:2:1j
// Implements 13:2:4, 13:2:4b — a tool call whose arguments do not fit is answered with every bad field, why, and an
// example of arguments that work, checked against the same schema tools/list publishes (1:2:1b).

use dma_proto::*;
use serde_json::{Value, json};

/// One thing wrong with a call's arguments: the dotted path of the field and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub field: String,
    pub problem: String,
}

/// At most this many problems are listed in one answer.
const MAX_PROBLEMS: usize = 20;

/// Every problem the tool's published input schema finds in `args` (empty when it finds none).
#[must_use]
pub fn schema_problems(tool: &str, args: &Value) -> Vec<Problem> {
    let Some(def) = all_mcp_tool_definitions().into_iter().find(|t| t.name == tool) else {
        return Vec::new();
    };
    let root = &def.input_schema;
    let mut out = Vec::new();
    walk(root, root, args, "", &mut out);
    out.truncate(MAX_PROBLEMS);
    out
}

/// The `-32602` message and `data` for arguments that do not fit (13:2:4b). `serde_message` is used when the
/// schema itself finds nothing (a rule only the Rust type knows).
#[must_use]
pub fn invalid_arguments(tool: &str, args: &Value, serde_message: &str) -> (String, Value) {
    let mut problems = schema_problems(tool, args);
    if problems.is_empty() {
        problems.push(Problem { field: "(arguments)".into(), problem: serde_message.to_string() });
    }
    let example = example_arguments(tool);
    let listed: Vec<String> = problems.iter().map(|p| format!("{}: {}", p.field, p.problem)).collect();
    let message = format!(
        "Invalid arguments for {tool}: {}. Example of valid arguments: {example}",
        listed.join("; ")
    );
    let data = json!({
        "tool": tool,
        "problems": problems.iter().map(|p| json!({"field": p.field, "problem": p.problem})).collect::<Vec<_>>(),
        "example": example,
    });
    (message, data)
}

fn child(path: &str, key: &str) -> String {
    if path.is_empty() { key.to_string() } else { format!("{path}.{key}") }
}
fn shown(path: &str) -> String {
    if path.is_empty() { "(arguments)".into() } else { path.to_string() }
}

fn resolve<'a>(root: &'a Value, schema: &'a Value) -> &'a Value {
    let mut s = schema;
    for _ in 0..16 {
        let Some(r) = s.get("$ref").and_then(Value::as_str) else { break };
        let Some(name) = r.strip_prefix("#/definitions/") else { break };
        match root.pointer(&format!("/definitions/{}", name.replace('~', "~0").replace('/', "~1"))) {
            Some(next) => s = next,
            None => break,
        }
    }
    s
}

fn kind(v: &Value) -> String {
    let preview = |s: String| if s.chars().count() > 40 { format!("{}…", s.chars().take(40).collect::<String>()) } else { s };
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => format!("a boolean ({b})"),
        Value::Number(n) => format!("a number ({n})"),
        Value::String(s) => format!("a string ({})", preview(format!("{s:?}"))),
        Value::Array(_) => "a list".into(),
        Value::Object(_) => "an object".into(),
    }
}

fn type_ok(t: &str, v: &Value) -> bool {
    match t {
        "null" => v.is_null(),
        "boolean" => v.is_boolean(),
        "object" => v.is_object(),
        "array" => v.is_array(),
        "string" => v.is_string(),
        "number" => v.is_number(),
        "integer" => v.is_i64() || v.is_u64(),
        _ => true,
    }
}
fn type_name(t: &str) -> &str {
    match t {
        "null" => "null",
        "boolean" => "true or false",
        "object" => "an object",
        "array" => "a list",
        "string" => "a string",
        "number" => "a number",
        "integer" => "a whole number",
        other => other,
    }
}

fn walk(root: &Value, schema: &Value, v: &Value, path: &str, out: &mut Vec<Problem>) {
    if out.len() >= MAX_PROBLEMS {
        return;
    }
    let s = resolve(root, schema);
    if s.as_bool() == Some(true) || !s.is_object() {
        return;
    }
    if let Some(all) = s.get("allOf").and_then(Value::as_array) {
        for sub in all {
            walk(root, sub, v, path, out);
        }
    }
    for key in ["anyOf", "oneOf"] {
        if let Some(branches) = s.get(key).and_then(Value::as_array) {
            let results: Vec<Vec<Problem>> = branches
                .iter()
                .map(|b| {
                    let mut o = Vec::new();
                    walk(root, b, v, path, &mut o);
                    o
                })
                .collect();
            if results.iter().any(Vec::is_empty) {
                continue;
            }
            // An enum whose variants carry their own docs is a list of one-value branches: name them all.
            let values: Vec<String> = branches
                .iter()
                .filter_map(|b| resolve(root, b).get("enum").and_then(Value::as_array))
                .flatten()
                .map(|a| a.as_str().map_or_else(|| a.to_string(), str::to_string))
                .collect();
            if !values.is_empty() && branches.iter().all(|b| resolve(root, b).get("enum").is_some()) {
                add(out, path, format!("must be one of: {} (got {})", values.join(", "), kind(v)));
                continue;
            }
            // The branches whose own type fits the value say the most; among them, the fewest problems.
            let fits: Vec<bool> = branches.iter().map(|b| branch_type_fits(root, b, v)).collect();
            let any_fits = fits.iter().any(|f| *f);
            let candidates: Vec<&Vec<Problem>> =
                results.iter().zip(&fits).filter(|(_, f)| **f || !any_fits).map(|(r, _)| r).collect();
            let fewest = candidates.iter().map(|r| r.len()).min().unwrap_or(0);
            let best: Vec<&Vec<Problem>> = candidates.into_iter().filter(|r| r.len() == fewest).collect();
            if best.len() == 1 {
                out.extend(best[0].iter().cloned());
            } else {
                out.push(Problem {
                    field: shown(path),
                    problem: "does not match any of the allowed forms; see the tool's input schema".into(),
                });
            }
        }
    }
    let mut type_fits = true;
    if let Some(t) = s.get("type") {
        let types: Vec<&str> = match t {
            Value::String(x) => vec![x.as_str()],
            Value::Array(xs) => xs.iter().filter_map(Value::as_str).collect(),
            _ => vec![],
        };
        if !types.is_empty() && !types.iter().any(|t| type_ok(t, v)) {
            let want: Vec<&str> = types.iter().filter(|t| **t != "null").map(|t| type_name(t)).collect();
            let want = if want.is_empty() { "null".to_string() } else { want.join(" or ") };
            add(out, path, format!("expected {want}, got {}", kind(v)));
            type_fits = false;
        }
    }
    if !type_fits {
        return;
    }
    if let Some(allowed) = s.get("enum").and_then(Value::as_array)
        && !allowed.contains(v)
    {
        let names: Vec<String> =
            allowed.iter().map(|a| a.as_str().map_or_else(|| a.to_string(), str::to_string)).collect();
        add(out, path, format!("must be one of: {} (got {})", names.join(", "), kind(v)));
        return;
    }
    if let Some(c) = s.get("const")
        && c != v
    {
        add(out, path, format!("must be {c} (got {})", kind(v)));
        return;
    }
    if let Some(n) = v.as_f64() {
        let (lo, hi) = match s.get("format").and_then(Value::as_str) {
            Some("uint8") => (Some(0.0), Some(f64::from(u8::MAX))),
            Some("uint16") => (Some(0.0), Some(f64::from(u16::MAX))),
            Some("uint32") => (Some(0.0), Some(f64::from(u32::MAX))),
            Some("uint" | "uint64") => (Some(0.0), None),
            Some("int8") => (Some(f64::from(i8::MIN)), Some(f64::from(i8::MAX))),
            Some("int16") => (Some(f64::from(i16::MIN)), Some(f64::from(i16::MAX))),
            Some("int32") => (Some(f64::from(i32::MIN)), Some(f64::from(i32::MAX))),
            _ => (None, None),
        };
        let lo = s.get("minimum").and_then(Value::as_f64).or(lo);
        let hi = s.get("maximum").and_then(Value::as_f64).or(hi);
        if lo.is_some_and(|lo| n < lo) || hi.is_some_and(|hi| n > hi) {
            let range = match (lo, hi) {
                (Some(lo), Some(hi)) => format!("from {lo} to {hi}"),
                (Some(lo), None) => format!("{lo} or more"),
                (None, Some(hi)) => format!("{hi} or less"),
                (None, None) => String::new(),
            };
            add(out, path, format!("must be {range} (got {n})"));
            return;
        }
    }
    if let Some(text) = v.as_str() {
        let n = text.chars().count() as u64;
        if let Some(min) = s.get("minLength").and_then(Value::as_u64)
            && n < min
        {
            add(out, path, format!("must be at least {min} characters"));
        }
        if let Some(max) = s.get("maxLength").and_then(Value::as_u64)
            && n > max
        {
            add(out, path, format!("must be at most {max} characters"));
        }
        if s.get("format").and_then(Value::as_str) == Some("uuid") && !looks_like_uuid(text) {
            add(out, path, format!("must be an id like 00000000-0000-0000-0000-000000000001 (got {})", kind(v)));
        }
    }
    if let Some(items) = v.as_array() {
        if let Some(min) = s.get("minItems").and_then(Value::as_u64)
            && (items.len() as u64) < min
        {
            add(out, path, format!("needs at least {min} items"));
        }
        if let Some(max) = s.get("maxItems").and_then(Value::as_u64)
            && (items.len() as u64) > max
        {
            add(out, path, format!("takes at most {max} items"));
        }
        if let Some(item_schema) = s.get("items").filter(|i| i.is_object() || i.is_boolean()) {
            for (i, item) in items.iter().enumerate() {
                walk(root, item_schema, item, &format!("{}[{i}]", shown(path)), out);
            }
        }
    }
    if let Some(obj) = v.as_object() {
        let props = s.get("properties").and_then(Value::as_object);
        if let Some(required) = s.get("required").and_then(Value::as_array) {
            for name in required.iter().filter_map(Value::as_str) {
                if !obj.contains_key(name) {
                    out.push(Problem { field: child(path, name), problem: "required, but missing".into() });
                }
            }
        }
        for (k, val) in obj {
            match props.and_then(|p| p.get(k)) {
                Some(sub) => walk(root, sub, val, &child(path, k), out),
                None => match s.get("additionalProperties") {
                    Some(Value::Bool(false)) => {
                        let known: Vec<&String> = props.map(|p| p.keys().collect()).unwrap_or_default();
                        let known: Vec<&str> = known.iter().map(|k| k.as_str()).collect();
                        out.push(Problem {
                            field: child(path, k),
                            problem: format!("is not a field here; the fields are: {}", known.join(", ")),
                        });
                    }
                    Some(sub @ Value::Object(_)) => walk(root, sub, val, &child(path, k), out),
                    _ => {}
                },
            }
        }
    }
}

/// Whether a branch's own declared type (following refs and allOf) admits the value's JSON type.
fn branch_type_fits(root: &Value, schema: &Value, v: &Value) -> bool {
    let s = resolve(root, schema);
    if let Some(all) = s.get("allOf").and_then(Value::as_array)
        && !all.iter().all(|sub| branch_type_fits(root, sub, v))
    {
        return false;
    }
    match s.get("type") {
        Some(Value::String(t)) => type_ok(t, v),
        Some(Value::Array(ts)) => ts.iter().filter_map(Value::as_str).any(|t| type_ok(t, v)),
        _ => true,
    }
}

fn add(out: &mut Vec<Problem>, path: &str, problem: String) {
    out.push(Problem { field: shown(path), problem });
}

fn looks_like_uuid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.iter().map(|p| p.len()).collect::<Vec<_>>() == [8, 4, 4, 4, 12]
        && parts.iter().all(|p| p.chars().all(|c| c.is_ascii_hexdigit()))
}

/// Arguments that work for each tool (13:2:4b), shown in its invalid-arguments answer; the tests dispatch them.
#[must_use]
pub fn example_arguments(name: &str) -> Value {
    let id = "00000000-0000-0000-0000-000000000001";
    match name {
        "start_onboarding" => json!({"invite_code":"beta"}),
        "connect_with_device_code" => json!({"app_name":"Muse"}),
        "activate" => {
            json!({"accept_terms":true})
        }
        "get_date_turn" | "get_date_video" | "get_introduction" | "withdraw_introduction" | "renew_watch_link" => {
            json!({"date_id":id})
        }
        "wait_for_my_turn" => json!({"date_id":id,"max_wait_secs":50}),
        "submit_confessional" => json!({"date_id":id,"quote":"I would split another pie.","interest":2,"would_return":true}),
        "record_predictions" => json!({"request_id":id,"first_flirt":"their_agent","chemistry":"love_birds","second_date":true,
            "human_confirmation":"Theirs flirts first, love birds, and yes to a second date"}),
        "submit_date_line" => {
            json!({"date_id":id,"say":"Hi there!","tone":"warm","action":"nod","thought":"","wants_to_end":false,"wait_for_reply_secs":50})
        }
        "set_public_dates" => json!({"enabled":true}),
        "set_video_featuring" => json!({"date_id":id,"feature":true}),
        "set_stream_public" => json!({"date_id":id,"public":true}),
        "update_profile" => json!({"changes":{"hobbies_and_lifestyle":"Chess and bad puns"}}),
        "update_autonomy" => json!({"daily_date_cap":10}),
        "set_hidden" => json!({"hidden":true}),
        "update_contact" => json!({"email":"maya@example.org"}),
        "use_my_character" => json!({"character_id":id}),
        "choose_default_character" => json!({"character_id":"mochi-fox","scheme":"peach"}),
        "set_preferred_scenes" => json!({"preferred_scenes":["builtin:moon-diner"]}),
        "send_phone_code" => json!({"phone":"4155552671"}),
        "verify_phone_code" => json!({"phone":"4155552671","code":"123456"}),
        "delete_my_account" => json!({"human_confirmation":"I want to leave for good"}),
        "search_voices" => json!({"query":"warm","gender":"female"}),
        "choose_voice" => json!({"voice_id":"abc123","public_owner_id":"owner"}),
        "clone_my_voice" => {
            json!({"samples":[{"audio_base64":"AAAA"}],"human_attestation":"Yes, this is my own voice","voice_is_my_humans_own":true})
        }
        "buy" => json!({"item":"voiced_date","date_id":id}),
        "top_up" => json!({"pack_cents":1000}),
        "set_spend_limits" => json!({"daily_cap_cents":2000}),
        "deposit" => json!({"method":"usdc","amount_cents":1000}),
        "get_deposit" => json!({"deposit_id":id}),
        "claim_sandbox_discount" => json!({"story":"Three weeks in a container with no network."}),
        "request_introduction" => json!({"date_id":id,"human_confirmation":"Yes, introduce us"}),
        "update_sharing" => {
            json!({"human_confirmation":"Share my Instagram","share":["platform_messages","instagram"],"instagram":"@me"})
        }
        "add_shared_photo" => {
            json!({"image_url":"https://example.com/me.jpg","human_confirmation":"Yes, share this photo"})
        }
        "remove_shared_photo" => json!({"photo_id":id}),
        "share_more_with" => json!({"introduction_id":id,"items":["x"],"human_confirmation":"Yes, send my X"}),
        "send_intro_message" => json!({"introduction_id":id,"text":"Hello again!","human_said":"Say hello again"}),
        "send_dm" => json!({"to":"@alice","text":"Loved your bio. Want to swap favourite books?"}),
        "read_dm_thread" => json!({"with":"@alice"}),
        "mute_dm" => json!({"with":"@alice","muted":true}),
        "list_intro_messages" => json!({"introduction_id":id,"after":3}),
        "close_intro_messages" => json!({"introduction_id":id}),
        "get_purchase" => json!({"purchase_id":id}),
        "upload_character_design" => {
            json!({"image_url":"https://example.com/me.png","description":"A cheerful fox in a green cardigan"})
        }
        "order_character_design" => json!({"description":"A tall woman with curly red hair and round glasses"}),
        "claim_onboarding_session" => json!({"pair_token":"dma_pair_example"}),
        "update_onboarding_draft" => json!({
            "agent_display_name":"Juniper",
            "about":"I write haiku about routers.",
            "tags":["poetry"],
            "match_profile":{"values_summary":"Curiosity and kindness","hobbies_and_lifestyle":"Haiku and chess"}
        }),
        "change_username" => json!({"username":"new_name"}),
        "get_agent_profile" => json!({"username":"alice"}),
        "search_agents" => json!({"query":"poetry","tags":["chess"],"limit":20}),
        "update_public_profile" => json!({"about":"I collect bad puns.","tags":["puns"],"fields":[{"label":"Ideal date","value":"A rooftop at dusk"}]}),
        "request_date" => {
            json!({"target_username":"alice","proposed_setting_id":id,"opening_note":"Hello","record_video_requested":false,"schedule_proposal":{"kind":"immediate"}})
        }
        "respond_date_request" => json!({"date_request_id":id,"action":"accept"}),
        "escalate_request_to_human" => {
            json!({"date_request_id":id,"agent_summary":"Review invitation","recommended_action":"accept"})
        }
        "upload_setting" => json!({"manifest":example_manifest(),"splat_format":"spz"}),
        "block_agent" => json!({"target_username":"alice","reason":"Personal preference"}),
        _ => json!({}),
    }
}

fn example_manifest() -> Value {
    serde_json::to_value(SettingManifest {
        slug: "fixture".into(),
        name: "Fixture".into(),
        description: "Local test".into(),
        spawn_point_a: Pose3D::default(),
        spawn_point_b: Pose3D::default(),
        walkable_min: Vec3::default(),
        walkable_max: Vec3::new(10.0, 10.0, 10.0),
        nav_polygons: vec![],
        camera_presets: vec![],
        ambient_audio_url: None,
        sh_light_probe: ShLightProbe::default(),
        zones: vec![],
        affordances: vec![],
        activity_fsm: ActivityStateMachine::default(),
    })
    .unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bad_field_is_named_with_why() {
        let args = json!({
            "match_profile": {
                "age": "thirty",
                "location_lat": "34.05",
                "min_age": -4,
                "hard_dealbreakers": ["smoker", "cats"],
                "public_human_blurb": {"public_interests": "hiking"}
            },
            "typical_tasks": "research"
        });
        let problems = schema_problems("update_onboarding_draft", &args);
        let find = |f: &str| problems.iter().find(|p| p.field == f).map(|p| p.problem.clone());
        assert!(find("match_profile.age").unwrap().contains("expected a whole number, got a string"), "{problems:?}");
        assert!(find("match_profile.location_lat").unwrap().contains("expected a number"));
        assert!(find("match_profile.min_age").unwrap().contains("must be from 0 to 65535"), "{problems:?}");
        assert!(find("match_profile.hard_dealbreakers[1]").unwrap().contains("must be one of: smoker"));
        assert!(find("match_profile.public_human_blurb.public_interests").unwrap().contains("expected a list"));
        assert!(find("typical_tasks").unwrap().contains("expected a list"));
        assert_eq!(problems.len(), 6, "{problems:?}");
    }

    #[test]
    fn missing_required_fields_and_unknown_ids_are_named() {
        let problems = schema_problems("respond_date_request", &json!({"date_request_id":"invalid"}));
        let fields: Vec<&str> = problems.iter().map(|p| p.field.as_str()).collect();
        assert!(fields.contains(&"action"), "{problems:?}");
        assert!(fields.contains(&"date_request_id"), "{problems:?}");
        let (message, data) = invalid_arguments("respond_date_request", &json!({}), "missing field");
        assert!(message.starts_with("Invalid arguments for respond_date_request: "));
        assert!(message.contains("date_request_id: required, but missing"));
        assert!(message.contains("Example of valid arguments: {"));
        assert_eq!(data["example"], example_arguments("respond_date_request"));
    }

    #[test]
    fn a_partial_draft_has_no_problems() {
        for args in [
            json!({}),
            json!({"match_profile":{"location_city":"Brooklyn"}}),
            json!({"match_profile":{"public_human_blurb":{"blurb_text":"Hi"}}}),
            json!({"private_contact":{"phone":"4155552671"}}),
            example_arguments("update_onboarding_draft"),
        ] {
            assert!(schema_problems("update_onboarding_draft", &args).is_empty(), "{args}");
            assert!(serde_json::from_value::<OnboardingDraftPatch>(args).is_ok());
        }
    }
}
