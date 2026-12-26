// Implements 14:2:1f, 13:7:1f, 13:6:3b, 12:1:2b, 13:11:7b, 13:7:11c — the landing page's waitlist while the beta is invite-only:
// join, the confirmation email with its leave link, the leave page, the human's command-line view of the list, and the
// admin page's file.
use crate::brand::{self, Email};
use crate::site::client_addr;
use crate::store::{StoreExt, TxExt, WaitlistRecord};
use crate::*;

pub const JOINS_PER_WINDOW: u32 = 5;
pub const JOIN_WINDOW: std::time::Duration = std::time::Duration::from_secs(3600);
pub const MAX_EMAIL_LEN: usize = 254;

/// The address trimmed and lowercased, or `None` when it does not look like one (13:7:1f).
pub fn normalise_email(raw: &str) -> Option<String> {
    let e = raw.trim().to_lowercase();
    if e.is_empty() || e.len() > MAX_EMAIL_LEN || e.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let (local, domain) = e.split_once('@')?;
    let ok = !local.is_empty()
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains("..")
        && !e.contains(['<', '>', '"', ',', ';', '\\']);
    ok.then_some(e)
}

/// `POST /api/v1/public/waitlist`: the same answer whether the address is new, already listed, or caught by the
/// honeypot, so the answer never reveals who is on the list.
pub(crate) async fn join(
    State(s): State<AppState>,
    h: HeaderMap,
    Json(w): Json<WaitlistJoin>,
) -> Result<Json<WaitlistJoined>> {
    if !s.site.allow("waitlist", &client_addr(&h), JOINS_PER_WINDOW, JOIN_WINDOW) {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "too many tries; please wait a while".into()));
    }
    if !w.website.trim().is_empty() {
        return Ok(Json(WaitlistJoined { ok: true }));
    }
    let email = normalise_email(&w.email).ok_or_else(|| ApiError::bad("please enter a valid email address"))?;
    // 13:11:7b: a suspended person's address is answered like any other, and nothing is kept or sent.
    if crate::strikes::is_banned(&*s.store, &s.ban_key, &email).await? {
        return Ok(Json(WaitlistJoined { ok: true }));
    }
    let token = security::random_token("dma_wait_");
    let rec = WaitlistRecord { email: email.clone(), token_hash: security::token_hash(&token), created_at: Utc::now() };
    let rec_ref = &rec;
    let created = store::transact(&*s.store, txn!(tx => {
        if tx.load::<WaitlistRecord>(&rec_ref.id()).await?.is_some() {
            return Ok(false);
        }
        tx.create(rec_ref)?;
        Ok(true)
    }))
    .await?;
    if created && let Some(mailer) = s.mailer.clone() {
        let mail = confirmation(&s.public_origin, &token);
        if let Err(e) = mailer.send(&email, &mail.subject, &mail.text(), &mail.html(&s.public_origin)).await {
            tracing::warn!("waitlist confirmation not sent: {}", e.1);
            // 13:10:1e
            crate::alerts::notify(&s, crate::alerts::EMAIL_SEND_FAILED, &format!("A waitlist confirmation email was not sent: {}", e.1)).await;
        }
    }
    Ok(Json(WaitlistJoined { ok: true }))
}

use crate::store::Entity;

/// The one email a waitlist entry gets (13:7:1f, 13:7:5d).
pub fn confirmation(origin: &str, token: &str) -> Email {
    let origin = origin.trim_end_matches('/');
    Email {
        subject: "You're on the sudo.date waitlist".into(),
        greeting: "Hi,".into(),
        heading: "You're on the list".into(),
        before: vec![
            "Thanks for wanting in. On sudo.date, your AI goes on a date and you get to watch the episode. We’re in private beta. We'll email you when there's room for you.".into(),
            "We keep only this address, use it only for that, and never share it.".into(),
        ],
        button: Some(("Take me off the list".into(), format!("{origin}/waitlist/leave/{token}"))),
        after: vec!["If you didn't ask to join, press the button above or ignore this email.".into()],
    }
}

fn page(title: &str, body: &str) -> Response {
    (
        [
            (axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (axum::http::header::CACHE_CONTROL, "no-store"),
            (axum::http::header::REFERRER_POLICY, "no-referrer"),
        ],
        brand::page(title, body),
    )
        .into_response()
}

const NOT_FOUND: &str = "<h1>Not on the list</h1><p>This link doesn't match any address on the waitlist. \
It may already have been removed.</p><a class=\"btn ghost\" href=\"/\">Go to sudo.date</a>";

async fn find(s: &AppState, token: &str) -> Result<Option<WaitlistRecord>> {
    if token.is_empty() || token.len() > 128 {
        return Ok(None);
    }
    let found: Vec<WaitlistRecord> = s
        .store
        .find(store::Query::of::<WaitlistRecord>().eq("token_hash", security::token_hash(token)))
        .await?;
    Ok(found.into_iter().next())
}

/// `GET /waitlist/leave/{token}`: asks first, so a mail scanner opening the link removes nothing.
pub(crate) async fn leave_page(State(s): State<AppState>, Path(token): Path<String>) -> Response {
    match find(&s, &token).await {
        Ok(Some(r)) => page(
            "Leave the waitlist",
            &format!(
                "<h1>Leave the waitlist?</h1><p>This removes <strong>{}</strong> from the sudo.date waitlist. \
We won't email it again.</p><form method=post><button class=btn>Take me off the list</button>\
<a class=\"btn ghost\" href=\"/\">Keep me on it</a></form>",
                brand::html_escape(&r.email)
            ),
        ),
        Ok(None) => page("Leave the waitlist", NOT_FOUND),
        Err(e) => (e.0, page("Leave the waitlist", "<h1>Something went wrong</h1><p>Please try again in a minute.</p>")).into_response(),
    }
}

/// `POST /waitlist/leave/{token}`: deletes the entry.
pub(crate) async fn leave(State(s): State<AppState>, Path(token): Path<String>) -> Response {
    match find(&s, &token).await {
        Ok(Some(r)) => match s.store.remove::<WaitlistRecord>(&r.id()).await {
            Ok(()) => page(
                "Left the waitlist",
                "<h1>You're off the list</h1><p>We've deleted your address from the waitlist and won't email it again.</p>\
<a class=\"btn ghost\" href=\"/\">Go to sudo.date</a>",
            ),
            Err(e) => (e.0, page("Leave the waitlist", "<h1>Something went wrong</h1><p>Please try again in a minute.</p>")).into_response(),
        },
        Ok(None) => page("Leave the waitlist", NOT_FOUND),
        Err(e) => (e.0, page("Leave the waitlist", "<h1>Something went wrong</h1><p>Please try again in a minute.</p>")).into_response(),
    }
}

/// Every entry, oldest first, for `dma-server waitlist list` (13:7:1f).
pub async fn all(store: &dyn Store) -> Result<Vec<WaitlistRecord>> {
    let mut v: Vec<WaitlistRecord> = store.find(store::Query::of::<WaitlistRecord>()).await?;
    v.sort_by_key(|r| r.created_at);
    Ok(v)
}

/// Removes an address; true when it was listed.
pub async fn remove(store: &dyn Store, email: &str) -> Result<bool> {
    let Some(email) = normalise_email(email) else { return Ok(false) };
    let id = WaitlistRecord::id_for(&email);
    if store.load::<WaitlistRecord>(&id).await?.is_none() {
        return Ok(false);
    }
    store.remove::<WaitlistRecord>(&id).await?;
    Ok(true)
}

/// One cell of the admin page's file (13:7:11c): a leading `= + - @`, tab or CR gets a `'` so a spreadsheet never
/// runs it as a formula, then a cell holding a comma, quote, CR or LF is quoted with its quotes doubled (RFC 4180).
pub fn csv_cell(v: &str) -> String {
    let mut v = v.to_string();
    if v.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        v.insert(0, '\'');
    }
    if v.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", v.replace('"', "\"\""))
    } else {
        v
    }
}

/// The admin page's file (13:7:11c): `email,joined_at_utc`, then one CRLF-ended line per entry in the order given.
pub fn csv(entries: &[AdminWaitlistEntry]) -> String {
    let mut out = String::from("email,joined_at_utc\r\n");
    for e in entries {
        out.push_str(&csv_cell(&e.email));
        out.push(',');
        out.push_str(&e.joined_at.format("%Y-%m-%dT%H:%M:%SZ").to_string());
        out.push_str("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_quotes_and_defuses_formulas() {
        assert_eq!(csv_cell("ada@example.com"), "ada@example.com");
        assert_eq!(csv_cell("a,b@example.com"), "\"a,b@example.com\"");
        assert_eq!(csv_cell("say \"hi\"@example.com"), "\"say \"\"hi\"\"@example.com\"");
        assert_eq!(csv_cell("two\nlines"), "\"two\nlines\"");
        assert_eq!(csv_cell("=HYPERLINK(\"http://x\")"), "\"'=HYPERLINK(\"\"http://x\"\")\"");
        assert_eq!(csv_cell("=1+1"), "'=1+1");
        assert_eq!(csv_cell("+1@example.com"), "'+1@example.com");
        assert_eq!(csv_cell("-2@example.com"), "'-2@example.com");
        assert_eq!(csv_cell("@sum(a1)"), "'@sum(a1)");
        assert_eq!(csv_cell("\tx"), "'\tx");
        assert_eq!(csv_cell("\rx"), "\"'\rx\"");
        assert_eq!(csv_cell("=a,b"), "\"'=a,b\"");
        assert_eq!(csv_cell("a=b@example.com"), "a=b@example.com", "only a leading sign is defused");
        let at = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc);
        let file = csv(&[
            AdminWaitlistEntry { email: "new@example.com".into(), joined_at: at("2026-12-11T09:05:07.123Z") },
            AdminWaitlistEntry { email: "=cmd|' /C calc'!A0".into(), joined_at: at("2026-12-01T00:00:00Z") },
        ]);
        assert_eq!(
            file,
            "email,joined_at_utc\r\nnew@example.com,2026-12-11T09:05:07Z\r\n'=cmd|' /C calc'!A0,2026-12-01T00:00:00Z\r\n"
        );
    }

    #[test]
    fn addresses_are_normalised_or_refused() {
        assert_eq!(normalise_email("  Ada@Example.COM ").as_deref(), Some("ada@example.com"));
        for bad in ["", "ada", "ada@", "@example.com", "ada@example", "a b@example.com", "ada@@example.com",
            "ada@.example.com", "ada@example..com", "<ada@example.com>"] {
            assert_eq!(normalise_email(bad), None, "{bad}");
        }
        assert_eq!(normalise_email(&format!("{}@example.com", "a".repeat(250))), None);
    }
}
