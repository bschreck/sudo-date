// Implements 13:5:1e, 13:7:5, 13:7:5a, 13:7:5b, 13:7:5d — the sudo.date brand for the server's own HTML pages
// (`/intro/{token}`, `/paid`) and for emails. The tokens are the site's own `tokens.css`, embedded at
// compile time, so the server and the site cannot drift apart.

/// The site's design tokens (13:7:5a).
pub const TOKENS_CSS: &str = include_str!("../../dma-site/tokens.css");
/// The product name as written in running text (1:1:1b).
pub const NAME: &str = "sudo.date";
/// 13:19:4a: the reference deployment's origin, as the code's served text writes it.
pub const REFERENCE_ORIGIN: &str = "https://sudo.date";
static ORIGIN: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// 13:19:4a: sets the public origin once, at start-up (`DMA_PUBLIC_ORIGIN`); later calls change nothing.
pub fn set_origin(origin: &str) {
    let _ = ORIGIN.set(origin.trim_end_matches('/').to_string());
}

/// The public origin set at start-up, else the reference deployment's.
pub fn origin() -> &'static str {
    ORIGIN.get().map_or(REFERENCE_ORIGIN, String::as_str)
}

/// The host of `origin` (no scheme, port or path), e.g. `sudo.date`.
pub fn host_of(origin: &str) -> &str {
    let rest = origin.split("://").nth(1).unwrap_or(origin);
    let rest = rest.split('/').next().unwrap_or(rest);
    rest.rsplit_once(':').map_or(rest, |(h, port)| if port.chars().all(|c| c.is_ascii_digit()) { h } else { rest })
}

/// 13:19:4a: `text` with the reference origin replaced by `origin`; unchanged when they are the same.
pub fn rebase_to<'a>(text: &'a str, origin: &str) -> std::borrow::Cow<'a, str> {
    let origin = origin.trim_end_matches('/');
    if origin == REFERENCE_ORIGIN || origin.is_empty() || !text.contains(REFERENCE_ORIGIN) {
        std::borrow::Cow::Borrowed(text)
    } else {
        std::borrow::Cow::Owned(text.replace(REFERENCE_ORIGIN, origin))
    }
}

/// 13:19:4a: `text` rebased to the origin set at start-up.
pub fn rebase(text: &str) -> std::borrow::Cow<'_, str> {
    rebase_to(text, origin())
}

/// 13:19:4a: the sender when `DMA_EMAIL_FROM` is unset: `sudo.date <dates@HOST>` for the origin's host.
pub fn default_from(origin: &str) -> String {
    format!("{NAME} <dates@{}>", host_of(origin.trim_end_matches('/')))
}
const FONTS: &str = "https://fonts.googleapis.com/css2?family=Fredoka:wght@700&family=Nunito:wght@400;700;800&family=JetBrains+Mono:wght@400;700&display=swap";
const MARK_SVG: &str = include_str!("../../dma-site/assets/mark.svg");
const HEART_PATH: &str =
    "M8 14C1 9.6-.6 5.2 1.8 2.6 3.9.4 6.6 1.1 8 3.3 9.4 1.1 12.1.4 14.2 2.6 16.6 5.2 15 9.6 8 14z";

/// The value of one `--sd-*` token, for places that cannot use custom properties (emails).
pub fn token(name: &str) -> &'static str {
    let key = format!("--sd-{name}:");
    TOKENS_CSS
        .lines()
        .map(str::trim)
        .find_map(|l| l.strip_prefix(key.as_str()))
        .map(|v| v.trim().trim_end_matches(';').trim())
        .unwrap_or_else(|| panic!("tokens.css has no --sd-{name}"))
}

/// Per-session Stripe Checkout branding (13:5:1e): form fields added to every Checkout Session,
/// since the Stripe account is shared and its own settings stay untouched.
pub fn checkout_branding() -> Vec<(&'static str, &'static str)> {
    // 13:19:4a: the mark on this deployment's own origin.
    static MARK: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let mark = MARK.get_or_init(|| format!("{}/assets/mark-512.png", origin())).as_str();
    vec![
        ("branding_settings[display_name]", NAME),
        ("branding_settings[icon][type]", "url"),
        ("branding_settings[icon][url]", mark),
        ("branding_settings[logo][type]", "url"),
        ("branding_settings[logo][url]", mark),
        ("branding_settings[background_color]", token("bg")),
        ("branding_settings[button_color]", token("action")),
        ("payment_intent_data[statement_descriptor_suffix]", "SUDODATE"),
    ]
}

pub fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn wordmark() -> String {
    format!(
        "<span class=wordmark aria-label=\"{NAME}\" role=img>sudo<svg class=heart viewBox=\"0 0 16 14\" aria-hidden=true>\
<path d=\"{HEART_PATH}\"/></svg>date</span>"
    )
}

const PAGE_CSS: &str = "\
*{box-sizing:border-box}\
body{margin:0;background:var(--sd-bg);color:var(--sd-ink);font:var(--sd-fs-md)/var(--sd-lh-body) var(--sd-font-body)}\
header{display:flex;align-items:center;gap:var(--sd-space-2);padding:var(--sd-space-3) var(--sd-space-5);background:var(--sd-surface);border-bottom:var(--sd-border) solid var(--sd-line)}\
header a{display:flex;align-items:center;gap:var(--sd-space-2);color:var(--sd-ink);text-decoration:none;min-height:var(--sd-touch)}\
header svg.mark{width:34px;height:34px}\
.wordmark{font:700 var(--sd-fs-xl)/1 var(--sd-font-display);letter-spacing:-.01em;white-space:nowrap}\
.wordmark .heart{width:.62em;height:.56em;margin:0 .03em;vertical-align:.02em;fill:var(--sd-action)}\
main{width:var(--sd-content);max-width:600px;margin:var(--sd-space-7) auto}\
.card{background:var(--sd-surface);border:var(--sd-border) solid var(--sd-line);border-radius:var(--sd-radius);box-shadow:var(--sd-shadow);padding:var(--sd-space-6) var(--sd-space-5)}\
h1{font:700 var(--sd-fs-3xl)/var(--sd-lh-display) var(--sd-font-display);letter-spacing:-.01em;margin:0 0 var(--sd-space-3)}\
p{margin:0 0 var(--sd-space-4)}\
.muted{color:var(--sd-muted)}\
form{display:flex;flex-wrap:wrap;gap:var(--sd-space-3);margin-top:var(--sd-space-5)}\
.btn{display:inline-flex;align-items:center;justify-content:center;min-height:var(--sd-touch);padding:0 var(--sd-space-5);\
font:800 var(--sd-fs-md) var(--sd-font-body);color:var(--sd-on-action);background:var(--sd-action);border:var(--sd-border) solid var(--sd-line);\
border-radius:var(--sd-radius-pill);box-shadow:var(--sd-shadow-sm);cursor:pointer;text-decoration:none}\
.btn:hover{background:var(--sd-action-hover)}\
.btn:active{transform:translate(2px,2px);box-shadow:var(--sd-shadow-press)}\
.btn.ghost{background:transparent;color:var(--sd-ink);box-shadow:none}\
.btn.ghost:hover{background:var(--sd-tint)}\
:focus-visible{outline:var(--sd-border) solid var(--sd-focus);outline-offset:var(--sd-space-1)}\
footer{text-align:center;font-size:var(--sd-fs-sm);color:var(--sd-muted);margin-bottom:var(--sd-space-6)}\
@media (max-width:520px){h1{font-size:var(--sd-fs-2xl)}main{margin-top:var(--sd-space-5)}}";

/// A full branded HTML page around `body` (trusted HTML; escape any user text before passing it).
pub fn page(title: &str, body: &str) -> String {
    let mark = MARK_SVG.replacen("<svg ", "<svg class=mark aria-hidden=true ", 1);
    format!(
        "<!doctype html><html lang=en><head><meta charset=utf-8>\
<meta name=viewport content=\"width=device-width, initial-scale=1\"><meta name=robots content=noindex>\
<title>{title} · {NAME}</title><link rel=icon href=\"/assets/favicon.svg\" type=\"image/svg+xml\">\
<link rel=preconnect href=\"https://fonts.gstatic.com\" crossorigin><link rel=stylesheet href=\"{FONTS}\">\
<style>{TOKENS_CSS}{PAGE_CSS}</style></head><body>\
<header><a href=\"/\">{mark}{wm}</a></header>\
<main><div class=card>{body}</div></main><footer>{NAME}</footer></body></html>",
        title = html_escape(title),
        wm = wordmark(),
    )
}

/// One transactional email with an HTML body and its plain-text twin (13:7:5d).
pub struct Email {
    pub subject: String,
    pub greeting: String,
    pub heading: String,
    /// Plain-text paragraphs before the button; escaped for HTML.
    pub before: Vec<String>,
    /// The one action: label and absolute URL.
    pub button: Option<(String, String)>,
    pub after: Vec<String>,
}

impl Email {
    pub fn text(&self) -> String {
        let mut out = format!("{}\n\n", self.greeting);
        for p in &self.before {
            out.push_str(p);
            out.push_str("\n\n");
        }
        if let Some((label, url)) = &self.button {
            out.push_str(&format!("{label}:\n{url}\n\n"));
        }
        for p in &self.after {
            out.push_str(p);
            out.push_str("\n\n");
        }
        out.push_str(&format!("-- \n$ {NAME} \u{2665}\n"));
        out
    }

    /// `origin` is the public origin the mark image is served from.
    pub fn html(&self, origin: &str) -> String {
        let (bg, surface, ink, muted, line, action, on_action) = (
            token("bg"),
            token("surface"),
            token("ink"),
            token("muted"),
            token("line"),
            token("action"),
            token("on-action"),
        );
        let (border, radius, pill) = (token("border"), token("radius"), token("radius-pill"));
        let body_font = "Nunito,'Segoe UI',Helvetica,Arial,sans-serif";
        let display_font = "Fredoka,Nunito,'Segoe UI',Helvetica,Arial,sans-serif";
        let mono_font = "'JetBrains Mono',ui-monospace,Menlo,Consolas,monospace";
        let para = |p: &String| {
            format!(
                "<p style=\"margin:0 0 16px;font:16px/1.55 {body_font};color:{ink}\">{}</p>",
                html_escape(p).replace('\n', "<br>")
            )
        };
        let before: String = self.before.iter().map(para).collect();
        let after: String = self
            .after
            .iter()
            .map(|p| {
                format!(
                    "<p style=\"margin:0 0 12px;font:14px/1.55 {body_font};color:{muted}\">{}</p>",
                    html_escape(p)
                )
            })
            .collect();
        let button = self
            .button
            .as_ref()
            .map(|(label, url)| {
                format!(
                    "<table role=presentation cellpadding=0 cellspacing=0 style=\"margin:8px 0 24px\"><tr>\
<td style=\"background:{action};border:{border} solid {line};border-radius:{pill};box-shadow:3px 3px 0 {line}\">\
<a href=\"{url}\" style=\"display:inline-block;padding:12px 24px;font:800 16px {body_font};color:{on_action};text-decoration:none\">{label}</a>\
</td></tr></table>",
                    url = html_escape(url),
                    label = html_escape(label),
                )
            })
            .unwrap_or_default();
        let origin = origin.trim_end_matches('/');
        format!(
            "<!doctype html><html lang=en><head><meta charset=utf-8><meta name=viewport content=\"width=device-width\">\
<title>{subject}</title></head><body style=\"margin:0;padding:0;background:{bg}\">\
<table role=presentation width=100% cellpadding=0 cellspacing=0 style=\"background:{bg}\"><tr><td align=center style=\"padding:32px 16px\">\
<table role=presentation width=100% cellpadding=0 cellspacing=0 style=\"max-width:560px\">\
<tr><td style=\"padding:0 0 16px\"><a href=\"{origin}/\" style=\"text-decoration:none;color:{ink}\">\
<img src=\"{origin}/assets/mark-180.png\" width=40 height=40 alt=\"\" style=\"vertical-align:middle;border:0\">\
<span style=\"font:700 24px/1 {display_font};color:{ink};vertical-align:middle;margin-left:8px\">sudo<span style=\"color:{action}\">&#9829;</span>date</span></a></td></tr>\
<tr><td style=\"background:{surface};border:{border} solid {line};border-radius:{radius};box-shadow:4px 4px 0 {line};padding:32px 24px\">\
<p style=\"margin:0 0 12px;font:16px/1.55 {body_font};color:{ink}\">{greeting}</p>\
<h1 style=\"margin:0 0 16px;font:700 26px/1.15 {display_font};color:{ink}\">{heading}</h1>\
{before}{button}{after}</td></tr>\
<tr><td style=\"padding:20px 4px 0;font:13px/1.5 {mono_font};color:{muted}\">\
<span style=\"color:{action}\">$</span> <a href=\"{origin}/\" style=\"color:{muted};text-decoration:underline\">{NAME}</a> <span style=\"color:{action}\">&#9829;</span></td></tr>\
</table></td></tr></table></body></html>",
            subject = html_escape(&self.subject),
            greeting = html_escape(&self.greeting),
            heading = html_escape(&self.heading),
        )
    }
}

/// `https://host` from an absolute URL, for emails whose sender only knows the link.
pub fn origin_of(url: &str) -> &str {
    let after_scheme = url.find("://").map(|i| i + 3).unwrap_or(0);
    match url[after_scheme..].find('/') {
        Some(i) => &url[..after_scheme + i],
        None => url,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 13:19:4a: served text is rebased only away from the reference origin.
    #[test]
    fn text_is_rebased_only_on_another_origin() {
        let text = "read https://sudo.date/skill.md, MCP at https://sudo.date/mcp";
        assert!(matches!(rebase_to(text, "https://sudo.date"), std::borrow::Cow::Borrowed(_)));
        assert!(matches!(rebase_to(text, "https://sudo.date/"), std::borrow::Cow::Borrowed(_)));
        assert_eq!(rebase_to(text, "http://localhost:8080/"), "read http://localhost:8080/skill.md, MCP at http://localhost:8080/mcp");
        assert_eq!(host_of("http://localhost:8080"), "localhost");
        assert_eq!(host_of("https://dates.example.org/x"), "dates.example.org");
        assert_eq!(default_from("https://sudo.date"), "sudo.date <dates@sudo.date>");
        assert_eq!(default_from("https://dates.example.org"), "sudo.date <dates@dates.example.org>");
        // Nothing set in tests: the reference origin.
        assert_eq!(origin(), REFERENCE_ORIGIN);
    }

    #[test]
    fn tokens_resolve_and_emails_have_both_parts() {
        assert_eq!(token("ink"), "#2E211B");
        assert_eq!(token("action"), "#B23F27");
        let e = Email {
            subject: "Hi".into(),
            greeting: "Hi Ada,".into(),
            heading: "A <test>".into(),
            before: vec!["Body".into()],
            button: Some(("Go".into(), "https://sudo.date/x?a=1&b=2".into())),
            after: vec![],
        };
        let text = e.text();
        assert!(text.contains("https://sudo.date/x?a=1&b=2\n") && text.contains("$ sudo.date \u{2665}"));
        let html = e.html("https://sudo.date");
        assert!(html.contains("A &lt;test&gt;") && html.contains("x?a=1&amp;b=2"));
        assert!(html.contains("https://sudo.date/assets/mark-180.png"));
        assert!(html.contains(">sudo.date</a>") && !text.contains("sudo date\n"));
        let b: std::collections::HashMap<_, _> = checkout_branding().into_iter().collect();
        assert_eq!(b["branding_settings[display_name]"], "sudo.date");
        assert_eq!(b["branding_settings[background_color]"], "#FBF3E6");
        assert_eq!(b["branding_settings[button_color]"], "#B23F27");
        assert_eq!(b["branding_settings[icon][url]"], "https://sudo.date/assets/mark-512.png");
        assert_eq!(b["branding_settings[logo][type]"], "url");
        let suffix = b["payment_intent_data[statement_descriptor_suffix]"];
        assert!(suffix == "SUDODATE" && suffix.len() <= 10, "suffix must always fit 22 chars");
        assert_eq!(origin_of("https://sudo.date/api/v1/x?t=1"), "https://sudo.date");
    }
}
