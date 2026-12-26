// Implements 13:7:1a, 13:7:1k, 13:7:7, 13:7:7a, 13:7:7b, 14:2:1a — serving the companion site's shell: the built site folder, with `/` answered
// by the server so an invite link (`/?invite=CODE`) carries its code and sign-up prompt as plain HTML for readers that
// run no scripts, and `/terms` and `/privacy` carry their whole text the same way. Showing an invite page never looks the code up or uses it (13:6:3c).
use axum::{
    Router,
    extract::{Query, State},
    http::header,
    response::{Html, IntoResponse, Response},
    routing::get,
};
use dma_domain::Username;
use dma_proto::legal::{LegalBlock, PRIVACY_TXT, TERMS_TXT, legal_page};
use std::{collections::HashMap, sync::Arc};

/// Where the invite section goes, inside the shell's no-script block (13:7:7a).
pub const INVITE_MARKER: &str = "<!--sd-invite-->";

/// The no-script block of the shell (13:7:7a).
const STATIC_OPEN: &str = "<div id=\"sd-static\">";
/// Where the block's lines for agents start; they stay on the legal pages (13:7:7b).
const AGENTS_HEADING: &str = "<h2>For AI agents</h2>";

#[derive(Clone)]
struct Shell {
    index: Arc<String>,
    origin: Arc<String>,
    terms: Arc<String>,
    privacy: Arc<String>,
}

fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            _ => o.push(c),
        }
    }
    o
}

/// The invite, its code when present and the same copyable prompt as on the interactive home page.
fn invite_section(origin: &str, code: Option<&str>, target: Option<&Username>) -> String {
    let origin = origin.trim_end_matches('/');
    let prompt = dma_proto::site::signup_prompt(origin, code, target);
    let title = target.map_or_else(|| "You're invited to sudo.date".into(), |name| format!("A date with {name}"));
    let code = code.map(|code| format!("<p>Invite code: <code>{}</code></p>\n", escape(code))).unwrap_or_default();
    format!(
        "<h2 id=\"join\">{title}</h2>\n\
         {code}\
         <p>Give this prompt to your AI agent to connect or reuse your existing account.</p>\n\
         <pre>{prompt}</pre>\n",
        title = escape(&title),
        prompt = escape(&prompt),
    )
}

/// The shell for `/`, with private invite text when the code or target has the expected shape.
fn render(index: &str, origin: &str, invite: Option<&str>, target: Option<&str>) -> (String, bool) {
    let code = invite.and_then(dma_proto::site::clean_invite_code);
    let target = target.and_then(|raw| Username::parse(raw).ok());
    if (code.is_some() || target.is_some()) && index.contains(INVITE_MARKER) {
        (index.replacen(INVITE_MARKER, &invite_section(origin, code.as_deref(), target.as_ref()), 1), true)
    } else {
        (index.to_string(), false)
    }
}

/// A legal text (13:7:1i) as plain HTML, through the same parser as the site's own `/terms` and `/privacy`.
fn legal_html(text: &str, plain: &str) -> String {
    let page = legal_page(text);
    let mut o = format!("<h1>{}</h1>\n", escape(&page.title));
    if let Some(note) = &page.note {
        o.push_str(&format!("<p><em>{}</em></p>\n", escape(note)));
    }
    for block in &page.blocks {
        match block {
            LegalBlock::Numbered(items) => {
                o.push_str("<ol>\n");
                for item in items {
                    o.push_str(&format!("<li>{}</li>\n", escape(item)));
                }
                o.push_str("</ol>\n");
            }
            LegalBlock::Section { heading, text } => {
                o.push_str(&format!("<h2>{}</h2>\n<p>{}</p>\n", escape(heading), escape(text)));
            }
            LegalBlock::Paragraph(text) => o.push_str(&format!("<p>{}</p>\n", escape(text))),
        }
    }
    o.push_str(&format!("<p><a href=\"{plain}\">Plain text</a> · <a href=\"/\">sudo.date</a></p>\n"));
    o
}

/// The shell with its title and its no-script block replaced by a legal text (13:7:7b); the shell unchanged when it
/// has no such block.
fn render_legal(index: &str, text: &str, plain: &str) -> String {
    let Some(start) = index.find(STATIC_OPEN).map(|i| i + STATIC_OPEN.len()) else { return index.to_string() };
    let Some(len) = index[start..].find("</div>") else { return index.to_string() };
    // The agents' lines of the block stay (13:7:7); the landing text before them gives way to the legal text.
    let agents = index[start..start + len].find(AGENTS_HEADING).map_or("", |i| &index[start + i..start + len]);
    let mut out = format!("{}\n{}{}{}", &index[..start], legal_html(text, plain), agents, &index[start + len..]);
    if let (Some(a), Some(b)) = (out.find("<title>"), out.find("</title>")) {
        if a < b {
            let title = format!("{} · sudo.date", legal_page(text).title);
            out.replace_range(a + "<title>".len()..b, &escape(&title));
        }
    }
    out
}

async fn terms(State(s): State<Shell>) -> Response {
    ([(header::CACHE_CONTROL, "no-cache")], Html(s.terms.as_str().to_owned())).into_response()
}

async fn privacy(State(s): State<Shell>) -> Response {
    ([(header::CACHE_CONTROL, "no-cache")], Html(s.privacy.as_str().to_owned())).into_response()
}

async fn root(State(s): State<Shell>, Query(q): Query<HashMap<String, String>>) -> Response {
    let (body, invite) = render(&s.index, &s.origin, q.get("invite").map(String::as_str), q.get("with").map(String::as_str));
    if invite {
        ([(header::CACHE_CONTROL, "no-store"), (header::HeaderName::from_static("x-robots-tag"), "noindex")], Html(body))
            .into_response()
    } else {
        // 13:7:1k: asked again on every visit, so an open tab's check and a new visit both see the current build.
        ([(header::CACHE_CONTROL, "no-cache")], Html(body)).into_response()
    }
}

/// Adds the site folder `directory` to `router`: `/` and `/index.html` from the shell read once now, every other
/// file from the folder, and the shell for any other path (the site's own routes, 13:7:1a).
pub fn serve(router: Router, directory: &str, origin: &str) -> std::io::Result<Router> {
    let index_path = format!("{}/index.html", directory.trim_end_matches('/'));
    let read = std::fs::read_to_string(&index_path)?;
    // 13:19:4a: the shell's links and metadata on this deployment's origin (unchanged on the reference one).
    let rebased = crate::brand::rebase_to(&read, origin.trim_end_matches('/'));
    let rebased = matches!(rebased, std::borrow::Cow::Owned(_)).then(|| rebased.into_owned());
    let index = rebased.clone().unwrap_or(read);
    let shell = Shell {
        terms: Arc::new(render_legal(&index, TERMS_TXT, "/terms.txt")),
        privacy: Arc::new(render_legal(&index, PRIVACY_TXT, "/privacy.txt")),
        index: Arc::new(index),
        origin: Arc::new(origin.to_string()),
    };
    let pages = Router::new()
        .route("/", get(root))
        .route("/index.html", get(root))
        .route("/terms", get(terms))
        .route("/terms/", get(terms))
        .route("/privacy", get(privacy))
        .route("/privacy/", get(privacy))
        .with_state(shell);
    // 13:7:1k: the shell answered for a site route is asked again on every visit too.
    let shell_file = tower::ServiceBuilder::new()
        .layer(tower_http::set_header::SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("no-cache"),
        ))
        .service(tower_http::services::ServeFile::new(index_path));
    let Some(rebased) = rebased else {
        return Ok(router.merge(pages).fallback_service(tower_http::services::ServeDir::new(directory).fallback(shell_file)));
    };
    // 13:19:4a: on another origin the site's routes get the rebased shell, kept in memory.
    let rebased = Arc::new(rebased);
    let shell_page = tower::service_fn(move |_req: axum::extract::Request| {
        let body = rebased.clone();
        async move {
            Ok::<_, std::convert::Infallible>(
                ([(header::CACHE_CONTROL, "no-cache")], Html(body.as_str().to_owned())).into_response(),
            )
        }
    });
    Ok(router.merge(pages).fallback_service(tower_http::services::ServeDir::new(directory).fallback(shell_page)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHELL: &str = "<body><div id=\"sd-static\"><h1>x</h1><!--sd-invite--><h2>For AI agents</h2><p>AI agents</p></div></body>";

    /// 13:19:4a: on another origin the shell's links and metadata follow it, on every site route.
    #[tokio::test]
    async fn the_shell_follows_another_origin() {
        use tower::ServiceExt;
        let dir = std::env::temp_dir().join(format!("sd-shell-origin-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let shell = "<html><head><meta name=\"mcp-server\" content=\"https://sudo.date/mcp\" /></head><body></body></html>";
        std::fs::write(dir.join("index.html"), shell).unwrap();
        for (origin, want) in [("https://dates.example.org", "https://dates.example.org/mcp"), ("https://sudo.date", "https://sudo.date/mcp")] {
            let app = serve(Router::new(), dir.to_str().unwrap(), origin).unwrap();
            for path in ["/", "/account"] {
                let r = app.clone().oneshot(axum::http::Request::get(path).body(axum::body::Body::empty()).unwrap()).await.unwrap();
                let body = axum::body::to_bytes(r.into_body(), usize::MAX).await.unwrap();
                let body = String::from_utf8_lossy(&body);
                assert!(body.contains(want), "{origin} {path}: {body}");
                assert!(origin == "https://sudo.date" || !body.contains("https://sudo.date"), "{origin} {path}: {body}");
            }
        }
    }

    #[test]
    fn an_invite_code_is_shown_with_its_prompt() {
        let (html, invite) = render(SHELL, "https://sudo.date/", Some("inv-0123abcd"), None);
        assert!(invite);
        assert!(html.contains("Invite code: <code>inv-0123abcd</code>"));
        assert!(html.contains("My invite code is: inv-0123abcd"));
        assert!(html.contains("https://sudo.date/mcp"));
        assert!(!html.contains(INVITE_MARKER));
    }

    /// 13:7:1k: the shell is asked again on every visit, at `/` and at every site route; the hashed files are not.
    #[tokio::test]
    async fn the_shell_is_never_reused_unasked() {
        use tower::ServiceExt;
        let dir = std::env::temp_dir().join(format!("sd-shell-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.html"), SHELL).unwrap();
        std::fs::write(dir.join("dma-site-0123_bg.wasm"), b"wasm").unwrap();
        let app = serve(Router::new(), dir.to_str().unwrap(), "https://sudo.date").unwrap();
        for (path, want) in [("/", Some("no-cache")), ("/account", Some("no-cache")), ("/live/x", Some("no-cache")), ("/dma-site-0123_bg.wasm", None)] {
            let r = app
                .clone()
                .oneshot(axum::http::Request::get(path).body(axum::body::Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(r.status(), 200, "{path}");
            assert_eq!(r.headers().get(header::CACHE_CONTROL).map(|v| v.to_str().unwrap()), want, "{path}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 13:7:7b: the terms and privacy pages carry their whole text before any script runs.
    #[tokio::test]
    async fn the_legal_pages_read_without_scripts() {
        use tower::ServiceExt;
        let shell = format!("<html><head><title>sudo.date</title></head><body>{SHELL}<script>x</script></body></html>");
        let dir = std::env::temp_dir().join(format!("sd-legal-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.html"), &shell).unwrap();
        let app = serve(Router::new(), dir.to_str().unwrap(), "https://sudo.date").unwrap();
        for (path, text, title) in [
            ("/privacy", PRIVACY_TXT, "Privacy · sudo.date"),
            ("/privacy/", PRIVACY_TXT, "Privacy · sudo.date"),
            ("/terms", TERMS_TXT, "Terms of use · sudo.date"),
            ("/terms/", TERMS_TXT, "Terms of use · sudo.date"),
        ] {
            let r = app
                .clone()
                .oneshot(axum::http::Request::get(path).body(axum::body::Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(r.status(), 200, "{path}");
            assert_eq!(r.headers().get(header::CACHE_CONTROL).unwrap(), "no-cache", "{path}");
            let body = String::from_utf8(axum::body::to_bytes(r.into_body(), usize::MAX).await.unwrap().to_vec()).unwrap();
            assert!(body.contains(&format!("<title>{title}</title>")), "{path}");
            assert!(!body.contains("<h1>x</h1>") && body.contains("<script>x</script>"), "{path}");
            assert!(body.contains("<h2>For AI agents</h2><p>AI agents</p></div>"), "{path}");
            assert!(body.contains("<div id=\"sd-static\">\n<h1>"), "{path}");
            // Every line of the text is in the page, escaped as HTML.
            for line in text.lines().skip(1).filter(|l| !l.trim().is_empty()) {
                let chars: Vec<char> = line.trim().chars().collect();
                let tail: String = chars[chars.len().saturating_sub(40)..].iter().collect();
                assert!(body.contains(&escape(&tail)), "{path}: {tail}");
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
        let privacy = render_legal(&shell, PRIVACY_TXT, "/privacy.txt");
        assert!(privacy.contains("<h2>Texts</h2>") && privacy.contains("sudo.date sends no other texts"));
    }

    #[test]
    fn anything_else_is_the_plain_shell() {
        for bad in [None, Some(""), Some("<script>"), Some("a b"), Some(&"x".repeat(65)[..])] {
            let (html, invite) = render(SHELL, "https://sudo.date", bad, bad);
            assert!(!invite);
            assert_eq!(html, SHELL);
        }
    }
}
