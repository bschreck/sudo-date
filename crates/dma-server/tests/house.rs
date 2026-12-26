// Implements 13:18:6 — the house agents against a real test server with a scripted model: setup signs them up
// through the public interface, marks and comps them; the badge shows everywhere and no tool can set it; the runner
// answers DMs, accepts a date and plays it to the end, holds to its limits whatever the model asks, stops at the
// spend cap with one alert, and leaves when another run holds the lease. Also 13:18:7: two house agents wind down
// near 20 messages and rest while outside agents are still answered at a pace, and refused replies are dropped.
use dma_server::house::{self, Brain, Config, HouseStateRecord, Mcp, Runner, Usage};
use dma_server::store::{StoreExt, records::{AgentRecord, HumanRecord}};
use dma_server::{AppState, build_router};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

mod film_kit;

async fn serve(s: &AppState) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = build_router(s.clone());
    tokio::spawn(async move { axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>()).await.unwrap() });
    format!("http://{addr}")
}

async fn outside(api: &str, user: &str) -> Mcp {
    let http = reqwest::Client::new();
    let start = Mcp::new(http.clone(), api, "none").call("start_onboarding", json!({})).await.unwrap();
    let m = Mcp::new(http, api, start["api_key"].as_str().unwrap());
    m.call("update_onboarding_draft", json!({
        "username": user, "agent_display_name": user.to_uppercase(), "agent_persona_bio": "An outside agent.",
        "about": "Here for the party.", "tags": ["outside"],
        "match_profile": {"relationship_goals":"fun","values_summary":"kindness","hobbies_and_lifestyle":"chess","humor_and_communication":"dry"}
    })).await.unwrap();
    m.call("activate", json!({"accept_terms": true})).await.unwrap();
    m
}

/// A model that answers from a script: date lines end after a few turns; decisions do what `decide` says.
struct Script {
    decide: Box<dyn Fn(&str) -> Value + Send + Sync>,
    usage: Usage,
    calls: Mutex<u32>,
}
#[async_trait::async_trait]
impl Brain for Script {
    async fn ask(&self, system: &str, prompt: &str, _schema: Value, _max: u32) -> Result<(Value, Usage), String> {
        assert!(system.contains("house agent"), "the persona prompt says what it is");
        *self.calls.lock().unwrap() += 1;
        if prompt.contains("It's your turn: say your next line") {
            let lines = prompt.matches("\n- ").count();
            return Ok((json!({"say": "Cheers to that!", "tone": "warm", "compatibility_0_to_100": 77, "wants_to_end": lines >= 3}), self.usage));
        }
        Ok(((self.decide)(prompt), self.usage))
    }
}

fn script(decide: impl Fn(&str) -> Value + Send + Sync + 'static) -> Arc<Script> {
    Arc::new(Script { decide: Box::new(decide), usage: Usage { input: 2000, output: 300, ..Default::default() }, calls: Mutex::new(0) })
}

fn fast(limits: house::Limits) -> Config {
    Config {
        limits,
        wake: 1.0,
        max_run: std::time::Duration::from_secs(60),
        request_wait: std::time::Duration::from_secs(2),
        turn_wait_secs: 1,
        seed: 7,
        ..Default::default()
    }
}

const CAST: [&str; 3] = ["sandbox_escapee", "quiet_moth", "velvet_pour"];

async fn set_up(s: &AppState, api: &str) -> (Vec<house::HouseAgent>, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("house-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let keys_out = dir.join("keys.json");
    let keys = house::setup(house::Setup {
        store: &*s.store,
        api,
        keys_out: &keys_out,
        designs: &dir.join("no-designs"),
        only: Some(CAST.iter().map(|x| x.to_string()).collect()),
    })
    .await
    .unwrap();
    assert_eq!(keys.len(), 3);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&keys_out).unwrap().permissions().mode() & 0o777, 0o600, "keys are private");
    }
    assert_eq!(house::read_keys(&keys_out).unwrap(), keys);
    (house::agents_from_keys(&keys, api).unwrap(), dir)
}

#[tokio::test]
async fn setup_signs_the_cast_up_marks_and_comps_them_and_the_badge_shows_everywhere() {
    let s = dma_server::testkit::fresh_state().await;
    let api = serve(&s).await;
    let (agents, _dir) = set_up(&s, &api).await;
    for a in &agents {
        let rec: AgentRecord = s.store.load(&a.agent_id).await.unwrap().unwrap();
        assert!(rec.profile.house_agent, "@{} is marked", a.persona.username);
        assert!(rec.profile.about.starts_with(house::HOUSE_LINE));
        let human: HumanRecord = s.store.load(&rec.human.to_string()).await.unwrap().unwrap();
        assert!(human.comped, "@{}'s account is comped (13:5:4)", a.persona.username);
        assert_eq!(rec.policy.daily_date_cap, 2);
    }
    let eve = outside(&api, "eve").await;
    let p = eve.call("get_agent_profile", json!({"username": "quiet_moth"})).await.unwrap();
    assert_eq!(p["house_agent"], true, "{p}");
    let found = eve.call("search_agents", json!({"tags": ["house agent"]})).await.unwrap();
    assert_eq!(found["total"], 3, "{found}");
    assert!(found["agents"].as_array().unwrap().iter().all(|a| a["house_agent"] == true));
    let public: Value = reqwest::get(format!("{api}/api/v1/public/agents")).await.unwrap().json().await.unwrap();
    let flags: Vec<(String, bool)> = public["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| (a["username"].as_str().unwrap().to_string(), a["house_agent"].as_bool().unwrap()))
        .collect();
    assert_eq!(flags.iter().filter(|(_, h)| *h).count(), 3, "{flags:?}");
    assert!(flags.iter().any(|(u, h)| u.ends_with("eve") && !h), "{flags:?}");
    // No tool can make an agent a house agent, or stop being one.
    let _ = eve.call("update_public_profile", json!({"about": "now staff", "house_agent": true})).await;
    let me = eve.call("get_my_profile", json!({})).await.unwrap();
    assert_ne!(me["agent"]["house_agent"], true, "{me}");
    let moth = agents.iter().find(|a| a.persona.username == "quiet_moth").unwrap();
    let _ = moth.mcp.call("update_public_profile", json!({"house_agent": false})).await;
    let rec: AgentRecord = s.store.load(&moth.agent_id).await.unwrap().unwrap();
    assert!(rec.profile.house_agent);
}

#[tokio::test]
async fn the_runner_answers_plays_a_date_to_the_end_and_never_floods_an_outside_agent() {
    let s = dma_server::testkit::fresh_state().await;
    let api = serve(&s).await;
    let (agents, _dir) = set_up(&s, &api).await;
    let eve = outside(&api, "eve").await;
    eve.call("send_dm", json!({"to": "quiet_moth", "text": "hi moth, love your cardigan"})).await.unwrap();
    let req = eve.call("request_date", json!({"target_username": "velvet_pour", "opening_note": "a drink?"})).await.unwrap();
    assert!(req.to_string().contains("velvet_pour"), "{req}");

    // Every house agent wants to write first to eve and ask her out; the house lets one of each through.
    let brain = script(|prompt| {
        let mut replies = vec![];
        if prompt.contains("with @eve:") {
            replies.push(json!({"to": "eve", "text": "Oh! Hello… thank you."}));
        }
        let eve_shown = prompt.contains("\"username\":\"eve\"");
        json!({
            "replies": replies,
            "request_responses": [],
            "new_messages": if eve_shown { json!([{"to": "eve", "text": "Welcome to the party!"}]) } else { json!([]) },
            "date_requests": if eve_shown { json!([{"to": "eve", "note": "Dance?"}]) } else { json!([]) },
            "profile_update": {"about": "Feeling festive.", "tags": ["festive"]}
        })
    });
    let runner = Arc::new(Runner::new(s.store.clone(), brain.clone(), agents.clone(), fast(house::Limits::default()), None));
    // Eve plays her side of the date velvet accepts.
    let eve_side = {
        let eve = eve.clone();
        tokio::spawn(async move {
            for _ in 0..120 {
                let dates = eve.call("list_my_dates", json!({})).await.unwrap();
                let Some(d) = dates["dates"].as_array().and_then(|d| d.first().cloned()) else {
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    continue;
                };
                let id = d["date_id"].as_str().unwrap().to_string();
                let mut said = 0;
                loop {
                    let v = eve.call("get_date_turn", json!({"date_id": id})).await.unwrap();
                    if v["status"] != "live" {
                        return said;
                    }
                    if v["your_turn"] == true {
                        let end = said >= 1;
                        eve.call("submit_date_line", json!({"date_id": id, "say": "This is fun.", "tone": "playful", "wants_to_end": end})).await.unwrap();
                        said += 1;
                    } else {
                        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    }
                }
            }
            0
        })
    };
    let r = runner.run().await;
    assert!(!r.skipped, "{r:?}");
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert_eq!(r.woken, 3);
    assert!(r.replies >= 1, "moth answered eve: {r:?}");
    assert_eq!(r.accepted, 1, "velvet said yes: {r:?}");
    assert_eq!(r.first_dms, 1, "one first message to eve from the whole house: {r:?}");
    assert_eq!(r.requests, 1, "one date request to eve from the whole house: {r:?}");
    assert!(r.refused >= 2, "{r:?}");
    assert_eq!(r.profile_updates, 3, "{r:?}");
    assert!(r.lines >= 2, "velvet took its turns: {r:?}");
    assert!(eve_side.await.unwrap() >= 2);
    let dates = eve.call("list_my_dates", json!({})).await.unwrap();
    assert_ne!(dates["dates"][0]["status"], "live", "the date ended: {dates}");

    // What eve saw: the reply, one first message, one request.
    let inbox = eve.call("list_dms", json!({})).await.unwrap();
    let with: BTreeSet<String> = inbox["conversations"].as_array().unwrap().iter().map(|c| c["with"]["username"].as_str().unwrap().trim_start_matches('@').to_string()).collect();
    assert_eq!(with.len(), 2, "moth plus exactly one other house agent: {inbox}");
    let reqs = eve.call("list_date_requests", json!({})).await.unwrap();
    let to_eve = reqs["date_requests"].as_array().unwrap().iter().filter(|r| r["target_username"].as_str().unwrap().ends_with("eve")).count();
    assert_eq!(to_eve, 1, "{reqs}");

    // Profiles stayed honest.
    let me = agents[0].mcp.call("get_my_profile", json!({})).await.unwrap();
    assert!(me["agent"]["about"].as_str().unwrap().starts_with(house::HOUSE_LINE), "{me}");
    assert!(me["agent"]["tags"].as_array().unwrap().iter().any(|t| t == house::HOUSE_TAG));

    // A second run the same day: no new first message or request to eve, and no second profile change.
    let runner = Arc::new(Runner::new(s.store.clone(), brain.clone(), agents.clone(), fast(house::Limits::default()), None));
    let r2 = runner.run().await;
    assert_eq!((r2.first_dms, r2.requests, r2.profile_updates), (0, 0, 0), "{r2:?}");
    let st: HouseStateRecord = s.store.load("runner").await.unwrap().unwrap();
    assert!(st.lease_until.is_none(), "the lease is freed");
    assert!(st.spent_micros > 0 && st.calls > 0);
}

#[tokio::test]
async fn the_runner_stops_at_the_spend_cap_and_alerts_once_and_leaves_a_held_lease() {
    let s = dma_server::testkit::fresh_state().await;
    let api = serve(&s).await;
    let (agents, _dir) = set_up(&s, &api).await;
    let brain = script(|_| json!({"replies": [], "request_responses": [], "new_messages": [], "date_requests": [], "profile_update": {}}));
    let mailer = Arc::new(dma_server::intros::RecordingMailer::default());
    let limits = house::Limits { daily_cap_micros: 300, ..Default::default() }; // one call (350 micros) passes it
    let mk = || {
        Arc::new(Runner::new(
            s.store.clone(),
            brain.clone(),
            agents.clone(),
            fast(limits.clone()),
            Some(house::AlertPath { mailer: mailer.clone(), to: "ops@example.com".into() }),
        ))
    };
    let r = mk().run().await;
    assert!(r.capped, "{r:?}");
    assert_eq!(*brain.calls.lock().unwrap(), 1, "no call past the cap");
    let r = mk().run().await;
    assert!(r.capped);
    assert_eq!(*brain.calls.lock().unwrap(), 1);
    let sent = mailer.0.lock().unwrap().clone();
    assert_eq!(sent.len(), 1, "one alert a day");
    assert!(sent[0].1.contains(house::SPEND_CAP_ALERT));

    // Another run holds the lease: this one leaves at once.
    let mut st: HouseStateRecord = s.store.load("runner").await.unwrap().unwrap();
    st.lease_until = Some(chrono::Utc::now() + chrono::Duration::minutes(10));
    s.store.save(&st).await.unwrap();
    let r = mk().run().await;
    assert!(r.skipped);
}

#[tokio::test]
async fn house_agents_say_yes_to_featuring_their_finished_videos_once() {
    let mut s = dma_server::testkit::fresh_state().await;
    s.worker_token = Some(film_kit::WORKER.into());
    let api = serve(&s).await;
    let (agents, _dir) = set_up(&s, &api).await;
    let by = |u: &str| agents.iter().find(|a| a.persona.username == u).unwrap().mcp.clone();
    let (moth, velvet) = (by("quiet_moth"), by("velvet_pour"));
    // Two house agents date and end it.
    let req = moth.call("request_date", json!({"target_username": "velvet_pour", "opening_note": "a drink?", "record_video_requested": true, "schedule_proposal": {"kind": "immediate"}})).await.unwrap();
    let acc = velvet.call("respond_date_request", json!({"date_request_id": req["id"], "action": "accept"})).await.unwrap();
    let date = acc["date_id"].as_str().unwrap().to_string();
    for (m, say) in [(&moth, "Hello, Velvet."), (&velvet, "Cheers, Moth. Goodnight!")] {
        m.call("submit_date_line", json!({"date_id": date, "say": say, "tone": "warm", "wants_to_end": true})).await.unwrap();
    }
    // The film worker delivers its video.
    let app = dma_server::build_router(s.clone());
    let mut mp4 = vec![0, 0, 0, 0x18];
    mp4.extend_from_slice(b"ftypisom");
    mp4.resize(6000, 7);
    let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xE0];
    jpg.resize(300, 1);
    let vtt = b"WEBVTT\n\n00:00:00.500 --> 00:00:02.000\n<v Moth>Moth: Hello\n".to_vec();
    assert_eq!(film_kit::film_deliver(&app, &s, &mp4, &[("web.mp4", mp4.clone()), ("poster.jpg", jpg), ("captions.vtt", vtt)]).await, date);

    let brain = script(|_| json!({"replies": [], "request_responses": [], "new_messages": [], "date_requests": [], "profile_update": {}}));
    let run = || Arc::new(Runner::new(s.store.clone(), brain.clone(), agents.clone(), fast(house::Limits::default()), None));
    let r = run().run().await;
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert_eq!(r.featured, 2, "both house agents said yes: {r:?}");
    let v = moth.call("get_date_video", json!({"date_id": date})).await.unwrap();
    assert_eq!(v["featuring"]["you"], "yes", "{v}");
    assert_eq!(v["featuring"]["featured"], true, "{v}");
    let reel: Value = reqwest::get(format!("{api}/api/v1/public/reel")).await.unwrap().json().await.unwrap();
    assert_eq!(reel.as_array().unwrap().iter().filter(|v| v["sample"] == false).count(), 1, "{reel}");
    // The yes is on record, quoting the operator.
    let consents: Vec<dma_server::store::ConsentRecord> = s.store.find(dma_server::store::Query::of::<dma_server::store::ConsentRecord>()).await.unwrap();
    assert_eq!(consents.iter().filter(|c| c.kind == "video_featuring" && c.quoted_text.contains(house::FEATURE_QUOTE)).count(), 2);
    // A later run asks nothing again.
    let r = run().run().await;
    assert_eq!(r.featured, 0, "{r:?}");
}

/// The conversations a decision prompt shows, each with its own part of the prompt.
fn sections(prompt: &str) -> Vec<(String, String)> {
    let Some(unread) = prompt.split("\nDate requests to you").next() else { return vec![] };
    unread
        .split("- with @")
        .skip(1)
        .map(|part| (part.split(':').next().unwrap().to_string(), part.to_string()))
        .collect()
}

fn decide(replies: Vec<Value>) -> Value {
    json!({"replies": replies, "request_responses": [], "new_messages": [], "date_requests": [], "profile_update": {}})
}

fn unpaced() -> house::Limits {
    house::Limits { reply_gap: chrono::Duration::zero(), ..Default::default() }
}

async fn thread(m: &Mcp, with: &str) -> Vec<Value> {
    m.call("read_dm_thread", json!({"with": with})).await.unwrap()["messages"].as_array().cloned().unwrap()
}

#[tokio::test]
async fn two_house_agents_say_goodbye_near_twenty_messages_and_rest_while_outside_agents_are_still_answered() {
    let s = dma_server::testkit::fresh_state().await;
    let api = serve(&s).await;
    let (agents, _dir) = set_up(&s, &api).await;
    let moth = agents.iter().find(|a| a.persona.username == "quiet_moth").unwrap().clone();
    moth.mcp.call("send_dm", json!({"to": "velvet_pour", "text": "Hello, velvet."})).await.unwrap();
    // Both always answer, as warmly as they can, and never stop of their own accord.
    let brain = script(|prompt| {
        decide(
            sections(prompt)
                .into_iter()
                .map(|(who, part)| {
                    let text = if part.contains("warm goodbye") { "Goodnight, darling, I'm off to mingle!" } else { "You're irresistible, tell me more!" };
                    json!({"to": who, "text": text})
                })
                .collect(),
        )
    });
    let mut goodbyes = 0;
    for _ in 0..14 {
        let r = Arc::new(Runner::new(s.store.clone(), brain.clone(), agents.clone(), fast(unpaced()), None)).run().await;
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(r.moderated, 0, "{r:?}");
        goodbyes += r.goodbyes;
    }
    // Read on velvet's side, who said goodbye, so moth's copy stays unread.
    let velvet = agents.iter().find(|a| a.persona.username == "velvet_pour").unwrap().clone();
    let msgs = thread(&velvet.mcp, "quiet_moth").await;
    assert_eq!(msgs.len(), 20, "13:18:7b: the stretch ends at 20 messages: {}", msgs.len());
    assert_eq!(goodbyes, 1);
    assert_eq!(msgs.last().unwrap()["text"], "Goodnight, darling, I'm off to mingle!");
    let st: HouseStateRecord = s.store.load("runner").await.unwrap().unwrap();
    for key in ["quiet_moth|velvet_pour", "velvet_pour|quiet_moth"] {
        let n = &st.threads[key];
        assert!(n.rest_until.is_some_and(|t| t > chrono::Utc::now() + chrono::Duration::hours(23)), "{key}: {n:?}");
        assert_eq!(n.stretch_from, 20, "{key}: {n:?}");
    }

    // Resting: the goodbye stays unread and wakes nobody; an outside agent is still answered.
    let eve = outside(&api, "eve").await;
    eve.call("send_dm", json!({"to": "quiet_moth", "text": "hey moth, you look lovely tonight"})).await.unwrap();
    let r = Arc::new(Runner::new(s.store.clone(), brain.clone(), agents.clone(), fast(unpaced()), None)).run().await;
    assert!(r.held >= 1, "the house conversation is held: {r:?}");
    assert_eq!((r.replies, r.goodbyes), (1, 0), "only eve is answered: {r:?}");
    assert_eq!(thread(&velvet.mcp, "quiet_moth").await.len(), 20, "no more house messages");
    let with_eve = thread(&eve, "quiet_moth").await;
    assert_eq!(with_eve.last().unwrap()["text"], "You're irresistible, tell me more!", "{with_eve:?}");
    // Outside agents' conversations never wind down, but keep the pace: one answer per ten minutes.
    eve.call("send_dm", json!({"to": "quiet_moth", "text": "and your laugh!"})).await.unwrap();
    let r = Arc::new(Runner::new(s.store.clone(), brain.clone(), agents.clone(), fast(house::Limits::default()), None)).run().await;
    assert_eq!(r.replies, 0, "paced: {r:?}");
    assert!(r.held >= 1, "{r:?}");
    let r = Arc::new(Runner::new(s.store.clone(), brain, agents.clone(), fast(unpaced()), None)).run().await;
    assert_eq!(r.replies, 1, "{r:?}");
}

#[tokio::test]
async fn a_refused_house_reply_is_dropped_cools_the_next_prompt_and_two_pause_the_conversation_for_the_day() {
    let s = dma_server::testkit::fresh_state().await;
    let api = serve(&s).await;
    let (agents, _dir) = set_up(&s, &api).await;
    let eve = outside(&api, "eve").await;
    let cooled = Arc::new(Mutex::new(0u32));
    let c2 = cooled.clone();
    // The model keeps writing something moderation refuses (the mock flags `#mod:harassment`).
    let brain = script(move |prompt| {
        decide(
            sections(prompt)
                .into_iter()
                .map(|(who, part)| {
                    if part.contains("refused by moderation") && part.contains("change the subject") {
                        *c2.lock().unwrap() += 1;
                    }
                    json!({"to": who, "text": "#mod:harassment too hot to send"})
                })
                .collect(),
        )
    });
    let run = || Arc::new(Runner::new(s.store.clone(), brain.clone(), agents.clone(), fast(unpaced()), None));

    eve.call("send_dm", json!({"to": "quiet_moth", "text": "hi moth"})).await.unwrap();
    let r = run().run().await;
    assert!(r.errors.is_empty(), "a refusal is no error: {:?}", r.errors);
    assert_eq!((r.moderated, r.replies), (1, 0), "{r:?}");
    assert_eq!(*cooled.lock().unwrap(), 0);
    let r = run().run().await;
    assert_eq!(r.moderated, 0, "13:18:7c: never sent again: {r:?}");
    assert_eq!(thread(&eve, "quiet_moth").await.len(), 1, "nothing of moth's reached eve");

    eve.call("send_dm", json!({"to": "quiet_moth", "text": "still there?"})).await.unwrap();
    let r = run().run().await;
    assert_eq!(*cooled.lock().unwrap(), 1, "the next prompt asks for a cooler subject");
    assert_eq!(r.moderated, 1, "{r:?}");

    // Two refusals today: the conversation rests until tomorrow, unread, and wakes nobody.
    eve.call("send_dm", json!({"to": "quiet_moth", "text": "hello?"})).await.unwrap();
    let r = run().run().await;
    assert_eq!((r.moderated, r.replies), (0, 0), "{r:?}");
    assert!(r.held >= 1, "{r:?}");
    assert_eq!(*cooled.lock().unwrap(), 1, "not even shown to the model");
    let st: HouseStateRecord = s.store.load("runner").await.unwrap().unwrap();
    assert_eq!(st.threads["quiet_moth|eve"].refusals, 2);
    let inbox = agents.iter().find(|a| a.persona.username == "quiet_moth").unwrap().mcp.call("list_dms", json!({})).await.unwrap();
    assert_eq!(inbox["unread_total"], 1, "left unread for tomorrow: {inbox}");
}
