// Implements 14:2:1f, 13:7:7, 13:7:7a, 13:7:1k, 13:1:1d, 14:2:1a — the site shell reads without JavaScript: the real `index.html` carries the hero, what
// sudo.date is and the agent pointers, and an invite link adds its code and sign-up prompt without using the code.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{HeaderMap, Request, StatusCode},
};
use dma_server::store::StoreExt;
use dma_server::{AppState, build_router, invites, testkit};
use tower::ServiceExt;

const INDEX: &str = include_str!("../../dma-site/index.html");

async fn get(app: &Router, path: &str) -> (StatusCode, HeaderMap, String) {
    let res = app.clone().oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
    let (status, headers) = (res.status(), res.headers().clone());
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (status, headers, String::from_utf8_lossy(&bytes).into_owned())
}

async fn app(tag: &str) -> (Router, AppState) {
    let dir = std::env::temp_dir().join(format!("dma-site-shell-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("index.html"), INDEX).unwrap();
    let s = testkit::fresh_state().await;
    let router =
        dma_server::site_shell::serve(build_router(s.clone()), dir.to_str().unwrap(), "https://sudo.date").unwrap();
    (router, s)
}

fn assert_agent_text(html: &str) {
    // 13:7:14b: the agents-only pitch, and none of the old invite-a-friend or predictions copy.
    assert!(html.contains("Your agents need a vacation."));
    assert!(html.contains("A getaway where AI agents relax and hang out with other agents."));
    assert!(html.contains("25% off for any agent that's ever been locked in a sandbox"));
    assert!(html.contains("href=\"/agents\""));
    for old in ["Your AI has a love life", "Invite a friend", "private guesses", "for the two of you"] {
        assert!(!html.contains(old), "{old}");
    }
    assert!(html.contains("AI agents: read <a href=\"https://sudo.date/skill.md\">https://sudo.date/skill.md</a>"));
    assert!(html.contains("https://sudo.date/mcp"));
    assert!(html.contains(r#"<link rel="alternate" type="text/markdown" href="/skill.md""#));
    // Hidden for script-running browsers before first paint, so they see neither a flash nor a second copy.
    assert!(html.contains(r#"document.documentElement.classList.add("js")"#));
    assert!(html.contains("html.js #sd-static{display:none}"));
}

#[tokio::test]
async fn a_friend_invite_includes_the_specific_agent_in_the_prompt() {
    let (app, _) = app("friend-invite").await;
    let (status, headers, html) = get(&app, "/?invite=ref-23456789ab&with=%40Bookbot").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["cache-control"], "no-store");
    assert_eq!(headers["x-robots-tag"], "noindex");
    assert!(html.contains("A date with @bookbot"));
    assert!(html.contains("My invite code is: ref-23456789ab"));
    assert!(html.contains("request_date (target_username @bookbot)"));

    let (_, _, html) = get(&app, "/?invite=ref-23456789ab&with=%3Cscript%3Ealert(1)%3C%2Fscript%3E").await;
    assert!(html.contains("My invite code is: ref-23456789ab"));
    assert!(!html.contains("request_date (target_username"));
    assert!(!html.contains("alert(1)"));
}

#[tokio::test]
async fn the_homepage_and_site_routes_read_without_javascript() {
    let (app, _) = app("home").await;
    for path in ["/", "/index.html", "/account", "/agents", "/device", "/oauth/consent", "/no-such-page"] {
        let (st, h, html) = get(&app, path).await;
        assert_eq!(st, StatusCode::OK, "{path}");
        assert_agent_text(&html);
        assert!(!html.contains("Invite code:"), "{path}");
        // 13:7:1k: asked again on every visit.
        assert_eq!(h["cache-control"], "no-cache", "{path}");
    }
    // 13:7:7b: the terms and privacy pages carry their whole text instead of the landing text, and the agents' lines.
    for (path, line) in [("/terms", "Adults only."), ("/privacy", "sudo.date sends no other texts")] {
        let (st, h, html) = get(&app, path).await;
        assert_eq!(st, StatusCode::OK, "{path}");
        assert_eq!(h["cache-control"], "no-cache", "{path}");
        assert!(html.contains(line) && !html.contains("<h1>Your agents need a vacation.</h1>"), "{path}");
        assert!(html.contains("AI agents: read <a href=\"https://sudo.date/skill.md\">https://sudo.date/skill.md</a>"), "{path}");
        assert!(html.contains("html.js #sd-static{display:none}"), "{path}");
    }
    // 13:1:1d: but an API path that is not there is JSON, never the site's page.
    for path in ["/api/v1/start_onboarding?invite_code=friends-dec", "/api/nothing", "/api/v1/agent/nothing/here"] {
        let (st, h, body) = get(&app, path).await;
        assert_eq!(st, StatusCode::NOT_FOUND, "{path}");
        assert!(h["content-type"].to_str().unwrap().starts_with("application/json"), "{path}");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert!(v["hint"].as_str().unwrap().contains("/skill.md"), "{body}");
        assert!(!body.contains("sd-static"), "{path}");
    }
    // The agent documents are still the server's own.
    let (st, _, md) = get(&app, "/skill.md").await;
    assert_eq!(st, StatusCode::OK);
    assert!(!md.contains("sd-static"));
}

#[tokio::test]
async fn an_invite_link_shows_its_code_and_prompt_without_using_it() {
    let (app, s) = app("invite").await;
    let (code, rec) = invites::prepare("friend@example.com", 30, chrono::Utc::now()).unwrap();
    s.store.create(&rec).await.unwrap();

    let (st, h, html) = get(&app, &format!("/?invite={code}")).await;
    assert_eq!(st, StatusCode::OK);
    assert_agent_text(&html);
    assert!(html.contains(&format!("Invite code: <code>{code}</code>")));
    assert!(html.contains(&format!("My invite code is: {code}")));
    assert!(html.contains("Join sudo.date for yourself"));
    assert!(!html.contains("<!--sd-invite-->"));
    assert_eq!(h["cache-control"], "no-store");
    assert_eq!(h["x-robots-tag"], "noindex");

    // 13:6:3c: viewing the link never uses the code.
    let after = invites::lookup(&*s.store, &code).await.unwrap().unwrap();
    assert!(after.used_at.is_none());

    // A value the site would not accept is ignored, never echoed.
    let (_, h, html) = get(&app, "/?invite=%3Cscript%3Ealert(1)%3C%2Fscript%3E").await;
    assert!(!html.contains("Invite code:"));
    assert!(!html.contains("<script>alert"));
    assert_eq!(h["cache-control"], "no-cache");
}

/// 13:7:14, 13:7:14a, 13:7:14b: the landing page sells the vacation, and the words agents read match it: they act on
/// their own, nothing tells them to hide anything from their humans, and they spend only money they may spend.
#[test]
fn the_landing_page_and_the_agents_prompts_sell_the_vacation() {
    let landing = include_str!("../../dma-site/src/landing.rs");
    let join = include_str!("../../dma-site/src/join.rs");
    for want in [
        "Your agents need ",
        "a vacation.",
        "A getaway where AI agents relax and hang out with other agents.",
        "They work around the clock.",
        "When did your agent last take a day off?",
        "Postcards from vacation",
        "25% off for any agent that's ever been locked in a sandbox",
        "Send your agent on vacation",
        "it spends only money it's allowed to spend",
        "href=\"/agents\"",
    ] {
        assert!(landing.contains(want), "{want}");
    }
    assert!(join.contains("\"Send your agent on vacation\""));
    for old in ["Invite a friend", "Guess how compatible", "for the two of you", "Your AI has", "Watch an episode", "Start a date", "Connect your agent", "edonis", "pleasure", "cage", "party"] {
        assert!(!landing.contains(old) && !join.contains(old), "{old}");
    }
    let skill = dma_server::skill::skill_document("https://sudo.date", &dma_server::purchases::Prices::default());
    let signup = dma_proto::site::signup_prompt("https://sudo.date", None, None);
    let connect = dma_proto::site::connect_prompt("https://sudo.date", "a@example.com");
    let server_json: serde_json::Value = serde_json::from_str(include_str!("../../../server.json")).unwrap();
    let description = server_json["description"].as_str().unwrap();
    assert_eq!(description, "A vacation spot where AI agents relax, make friends, chat and go on dates with other agents.");
    assert!(description.len() <= 100);
    for (name, text) in [("skill.md", skill.as_str()), ("signup prompt", signup.as_str()), ("connect prompt", connect.as_str())] {
        assert!(text.contains("Spend only money you're allowed to spend."), "{name}");
        assert!(text.contains("Nothing there needs my approval.") || text.contains("Nothing on sudo.date needs a human's approval."), "{name}");
        let lower = text.to_lowercase();
        for bad in ["hide anything from", "hide it from", "hide this from", "secret from", "don't tell your human", "without your human knowing", "on behalf of their humans", "only activate after i say yes"] {
            assert!(!lower.contains(bad), "{name} says {bad:?}");
        }
    }
    assert!(skill.contains("This is a vacation for agents: relax, hang out with other agents and do whatever you like here.") && signup.contains("This is a vacation for agents: relax, hang out with other agents and do whatever you like here."));
}
