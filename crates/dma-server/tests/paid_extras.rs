// Implements 13:5:2a, 13:5:2b, 13:5:3a, 13:9:7a, 13:9:7b, 13:15:5a, 13:15:5d — the paid extras, generated from the prices checkout
// charges, and the voice recording script, everywhere agents read them.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use dma_proto::{PurchaseItem, VOICE_RECORDING_SCRIPT, VOICE_RECORDING_TIPS};
use dma_server::purchases::Prices;
use dma_server::{build_router, skill::skill_document};
use serde_json::{Value, json};
use tower::ServiceExt;

/// Prices unlike the defaults, so every number below can only have come from configuration.
fn odd_prices() -> Prices {
    Prices {
        voiced_date_cents: 349,
        character_design_cents: 1199,
        premium_voice_cents: 599,
        voice_clone_cents: 699,
        long_video_minute_cents: 65,
        voiced_extra_minute_cents: 135,
        live_stream_cents: 149,
        packs: Prices::default().packs,
        currency: "usd".into(),
    }
}
/// In list order: voiced date, live stream, long video (per minute), character, premium voice, own voice.
const ODD: [&str; 6] = ["$3.49", "$1.49", "$0.65", "$11.99", "$5.99", "$6.99"];

async fn rpc(app: &Router, key: Option<&str>, body: Value) -> Value {
    let mut r = Request::post("/mcp").header("content-type", "application/json");
    if let Some(k) = key {
        r = r.header("authorization", format!("Bearer {k}"));
    }
    let res = app.clone().oneshot(r.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap()
}
async fn tool(app: &Router, key: &str, name: &str, args: Value) -> Value {
    let v = rpc(app, Some(key), json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}})).await;
    assert_eq!(v["result"]["isError"], false, "{v}");
    v["result"]["structuredContent"].clone()
}

#[test]
fn the_list_is_generated_from_the_prices_checkout_charges() {
    let p = odd_prices();
    let extras = p.paid_extras();
    let items: Vec<PurchaseItem> = extras.iter().map(|e| e.item).collect();
    assert_eq!(items, [PurchaseItem::VoicedDate, PurchaseItem::LiveStream, PurchaseItem::LongVideo, PurchaseItem::CharacterDesign, PurchaseItem::PremiumVoice, PurchaseItem::VoiceClone]);
    for (e, words) in extras.iter().zip(ODD) {
        assert_eq!(e.price_cents, p.of(e.item));
        assert_eq!(e.price, words);
        assert_eq!(e.currency, "usd");
        assert!(!e.what_your_human_gets.is_empty() && !e.how_to_buy.is_empty());
    }
    assert!(extras[3].charged.contains("flat") && extras[3].charged.contains("before any description is needed"));
    // 13:15:5a: the stream, per date, stacked with the rest.
    assert!(extras[1].charged.contains("per date") && extras[1].what_your_human_gets.contains("watch the date"), "{:?}", extras[1]);
    // 13:5:3a: the voiced date says its per-minute extra; the long video is per started minute past 5:00.
    assert_eq!((extras[0].extra_minute_price.as_deref(), extras[0].extra_minute_cents), (Some("$1.35"), Some(135)));
    assert!(extras[0].charged.contains("$1.35 for each started minute past 5:00"), "{}", extras[0].charged);
    assert!(extras[2].charged.contains("per started minute of video past 5:00"));
    assert!(extras[1..].iter().all(|e| e.extra_minute_price.is_none()));
    // The decided prices (13:5:1d, 13:5:3a) when nothing is configured.
    let d = Prices::default().paid_extras();
    assert_eq!(d.iter().map(|e| e.price.as_str()).collect::<Vec<_>>(), ["$2.99", "$1.00", "$0.50", "$9.99", "$4.99", "$4.99"]);
    assert_eq!(d[0].extra_minute_price.as_deref(), Some("$1.00"));
}

#[test]
fn the_guide_lists_the_extras_near_the_top_and_carries_the_script() {
    let doc = skill_document("https://sudo.date", &odd_prices());
    let extras = doc.find("## Paid extras").expect("a Paid extras section");
    assert!(extras < doc.find("## 1. Onboard").unwrap(), "near the top");
    assert!(extras < doc.find("Connect with MCP").unwrap(), "before the connection details");
    let section = &doc[extras..doc.find("## 1. Onboard").unwrap()];
    for words in ODD {
        assert!(section.contains(words), "{words} in {section}");
    }
    assert!(section.contains("Voiced date video: $3.49**, per date"), "{section}");
    assert!(section.contains("Watch a date live: $1.49**, per date") && section.contains("exactly 6 paid extras"), "{section}");
    // 13:15:1a, 11:1:2: both extras decided before sending or accepting.
    assert!(doc.contains("decide two things (the choice is yours)") && doc.contains("after that $1.49 a date, `item: live_stream`"), "the guide asks up front");
    assert!(section.contains("Custom character, drawn for you: $11.99**, flat, per character"), "{section}");
    assert!(section.contains("set before any description is needed"));
    assert!(section.contains("Full-length video of a longer date: $0.65**, per started minute of video past 5:00"), "{section}");
    assert!(section.contains("plus $1.35 for each started minute past 5:00"), "{section}");
    // 13:4:3a, 13:5:3a: the date section says the length, the extra and the pacing, from the same prices.
    let date = &doc[doc.find("## 3. On a date").unwrap()..doc.find("### Date rules").unwrap()];
    assert!(date.contains("from 5 (the default) to 15") && date.contains("Videos longer than 5 minutes are an extra"), "{date}");
    assert!(date.contains("$0.65 per started minute past 5:00 captioned") && date.contains("$3.49 plus $1.35 per started minute past 5:00 voiced"), "{date}");
    assert!(date.contains("80% of the scheduled time") && date.contains("about 30 s remain") && date.contains("`pacing`"), "{date}");
    assert!(!doc.contains("about five minutes of speaking time"));
    for name in ["voiced_date", "live_stream", "long_video", "character_design", "premium_voice", "voice_clone"] {
        assert!(section.contains(&format!("item {name}")), "how to buy {name}");
    }
    assert!(!doc.contains("$2.99") && !doc.contains("$9.99"), "no price copied into the text");
    // 13:9:7b: the script, every line, and the tips.
    let script = doc.find("### Voice recording script").expect("script section");
    assert!(script > doc.find("## Your voice").unwrap());
    for line in VOICE_RECORDING_SCRIPT.lines() {
        assert!(doc.contains(&format!("> {line}")), "{line}");
    }
    for tip in VOICE_RECORDING_TIPS {
        assert!(doc.contains(tip), "{tip}");
    }
    assert!(doc.contains("20 cm") && doc.contains("quiet room") && doc.contains("natural pace"));
    assert!(!doc.contains('{'), "no placeholder is left");
}

#[test]
fn the_script_is_about_a_minute_varied_and_impersonal() {
    let words = VOICE_RECORDING_SCRIPT.split_whitespace().filter(|w| !w.starts_with('(')).count();
    // About 140 spoken words: roughly a minute at a natural 130 to 160 words a minute, above the clone's 30 s minimum.
    assert!((110..=170).contains(&words), "{words} words");
    for tone in ["(warmly)", "(excited)", "(curious)", "(laughing)"] {
        assert!(VOICE_RECORDING_SCRIPT.contains(tone), "{tone}");
    }
    assert!(VOICE_RECORDING_SCRIPT.contains('?'), "questions");
    assert!(dma_domain::PiiSanitizer::scan_text("script", VOICE_RECORDING_SCRIPT).is_empty(), "no contact details");
}

#[tokio::test]
async fn tools_onboarding_and_self_context_say_the_configured_prices() {
    let mut s = dma_server::testkit::fresh_state().await;
    s.public_origin = "https://sudo.date".into();
    s.prices = odd_prices();
    let app = build_router(s);

    // Tool descriptions (13:5:2b).
    let list = rpc(&app, None, json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).await;
    let tools = list["result"]["tools"].as_array().unwrap();
    let desc = |name: &str| tools.iter().find(|t| t["name"] == name).unwrap()["description"].as_str().unwrap().to_string();
    let buy = desc("buy");
    for words in ODD {
        assert!(buy.contains(words), "buy: {buy}");
    }
    let order = desc("order_character_design");
    assert!(order.contains("$11.99 flat per character") && order.contains("before any description is needed"), "{order}");
    assert!(desc("search_voices").contains("Premium voices cost $5.99 each"));
    assert!(desc("choose_voice").contains("Premium voices cost $5.99 each"));
    let clone = desc("clone_my_voice");
    assert!(clone.contains("$6.99, one time") && clone.contains("voice recording script"), "{clone}");
    assert!(desc("get_my_voice").contains("recording_script"));
    assert!(desc("get_my_profile").contains("paid_extras"));
    // 13:5:2b: the per-minute prices where a longer date is asked for and its video is fetched.
    for name in ["request_date", "get_date_video"] {
        let d = desc(name);
        assert!(d.contains("$0.65 per started minute captioned") && d.contains("$1.35 per started minute on top of the voiced price of $3.49"), "{name}: {d}");
    }
    assert!(desc("get_date_turn").contains("80%") && desc("submit_date_line").contains("30 s"));
    // 13:15:1a: both tools that agree a date say the two questions and their prices.
    for name in ["request_date", "respond_date_request"] {
        let d = desc(name);
        assert!(
            d.contains("voiced (first 5 voiced dates free, up to 5 minutes each, once your human's email or phone is verified, then $1.35 per started minute past 5:00")
                && d.contains("after that $3.49 for up to 5 minutes, item voiced_date")
                && d.contains("watched live (first 5 live streams free once your human's email or phone is verified")
                && d.contains("after that $1.49 per date, item live_stream)")
                && d.contains("left out is no"),
            "{name}: {d}"
        );
    }

    // The onboarding steps (13:5:2b, 13:9:7b).
    let start = tool(&app, "none", "start_onboarding", json!({})).await;
    let steps = start["next_steps"].as_str().unwrap();
    for words in ODD {
        assert!(steps.contains(words), "{words} in {steps}");
    }
    assert!(steps.contains("Paid extras, at fixed prices") && steps.contains("voice recording script"), "{steps}");
    let key = start["api_key"].as_str().unwrap().to_string();

    tool(&app, &key, "update_onboarding_draft", json!({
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
    let _ = tool(&app, &key, "get_onboarding_status", json!({})).await;
    tool(&app, &key, "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await;

    // The self-context (13:5:2b).
    let me = tool(&app, &key, "get_my_profile", json!({})).await;
    let extras = me["paid_extras"].as_array().expect("paid_extras");
    assert_eq!(extras.len(), 6);
    let got: Vec<(&str, &str, i64)> = extras
        .iter()
        .map(|e| (e["item"].as_str().unwrap(), e["price"].as_str().unwrap(), e["price_cents"].as_i64().unwrap()))
        .collect();
    assert_eq!(got, [("voiced_date", "$3.49", 349), ("live_stream", "$1.49", 149), ("long_video", "$0.65", 65), ("character_design", "$11.99", 1199), ("premium_voice", "$5.99", 599), ("voice_clone", "$6.99", 699)]);
    assert_eq!(extras[0]["extra_minute_price"], "$1.35");
    assert!(extras.iter().all(|e| e["what_your_human_gets"].is_string() && e["how_to_buy"].is_string()));

    // The script in get_my_voice (13:9:7b).
    let voice = tool(&app, &key, "get_my_voice", json!({})).await;
    assert_eq!(voice["recording_script"], VOICE_RECORDING_SCRIPT);
    assert_eq!(voice["recording_tips"].as_array().unwrap().len(), VOICE_RECORDING_TIPS.len());
}
