// Implements 13:6:3a, 14:2:1f, 13:17:1c, 13:6:3e, 13:13:10b, 13:6:3c, 13:6:3d, 13:11:7b, 13:13:4d — personal, single-use invite codes: making one, the invite email, checking and
// using a code, whether the site is still invite-only, and the human's `dma-server invite` command.
use crate::brand::Email;
use crate::intros::Mailer;
use crate::store::{AgentRecord, Entity, InviteRecord, StoreExt};
use crate::*;

/// Every personal code starts with this; the rest is 32 lowercase hex digits (128 random bits).
pub const PREFIX: &str = "inv-";
const RANDOM_HEX: usize = 32;
pub const DEFAULT_DAYS: i64 = 30;
pub const MAX_DAYS: i64 = 365;
/// The sender when `DMA_EMAIL_FROM` is not set (13:6:1d).
pub const DEFAULT_FROM: &str = "sudo.date <dates@sudo.date>";
/// The origin of the invite link when `DMA_PUBLIC_ORIGIN` is not set (13:6:1c).
pub const DEFAULT_ORIGIN: &str = crate::brand::REFERENCE_ORIGIN;
/// How long a server remembers whether any personal invite is open (12:1:2f).
const OPEN_TTL: std::time::Duration = std::time::Duration::from_secs(60);

/// A fresh personal code.
pub fn new_code() -> String {
    use rand::RngCore;
    let mut b = [0u8; RANDOM_HEX / 2];
    rand::rngs::OsRng.fill_bytes(&mut b);
    format!("{PREFIX}{}", hex::encode(b))
}

/// Whether `code` has the shape of a personal code, so only those are looked up.
pub fn looks_personal(code: &str) -> bool {
    code.strip_prefix(PREFIX)
        .is_some_and(|r| r.len() == RANDOM_HEX && r.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

/// Whether a personal invite can be used at `now`.
pub fn usable(i: &InviteRecord, now: DateTime<Utc>) -> std::result::Result<(), InviteProblem> {
    if i.used_at.is_some() {
        Err(InviteProblem::Used)
    } else if i.expires <= now {
        Err(InviteProblem::Expired)
    } else {
        Ok(())
    }
}

/// The refusal for a code that is neither a shared code nor a personal one we know.
pub fn unknown_code() -> ApiError {
    ApiError(StatusCode::FORBIDDEN, "sudo.date is in private beta: a valid invite_code is required".into())
}

/// The refusal for a personal code that exists but cannot be used (13:6:3c).
pub fn refusal(i: &InviteRecord, p: InviteProblem) -> ApiError {
    let msg = match p {
        InviteProblem::Used => {
            "This invite code has already been used. Each invite works once; ask for a fresh one.".to_string()
        }
        InviteProblem::Expired => format!(
            "This invite code expired on {}. Ask for a fresh one.",
            i.expires.format("%B %-d, %Y")
        ),
    };
    ApiError(StatusCode::FORBIDDEN, msg)
}

/// The personal invite a code names, if it has the shape of one and exists.
pub async fn lookup(store: &dyn Store, code: &str) -> Result<Option<InviteRecord>> {
    if !looks_personal(code) {
        return Ok(None);
    }
    store.load::<InviteRecord>(&security::token_hash(code)).await
}

/// The refusal an agent gets when the invite it carried into a connection is not valid (13:13:4d).
pub const NOT_VALID_FOR_AGENT: &str = "that invite code isn't valid; ask your human for theirs (or start without invite and they type it on the approval page)";

/// Whether `code` would let a new person sign up now, without using it (13:13:4d, 13:7:1e): a configured shared
/// code, or a personal invite that exists, unused and unexpired. A personal invite is only marked used at approval.
pub async fn verify(s: &AppState, code: &str) -> Result<bool> {
    let code = code.trim();
    if code.is_empty() || code.len() > 64 {
        return Ok(false);
    }
    // 13:6:3e: the operator's test invite is a shared code that never runs out.
    if crate::test_accounts::is_test_invite(s, code)
        || s.invite_codes.iter().fold(false, |found, k| crate::site::same_secret(k, code) | found)
    {
        return Ok(true);
    }
    // 13:17:1c: a human's referral link, while their agent is active.
    if crate::referrals::looks_referral(code) {
        return Ok(crate::referrals::referrer_of(s, code).await?.is_some());
    }
    Ok(lookup(&*s.store, code).await?.is_some_and(|i| usable(&i, Utc::now()).is_ok()))
}

/// The invite an agent's device authorization carries from its start (13:13:8a, 13:13:4d): a code of the site's
/// shape that `verify` accepts is kept; one that is not valid is refused while sign-up needs a code (`Err` with the
/// agent's words) and dropped once it is open.
pub async fn carried(s: &AppState, raw: Option<&str>) -> Result<Option<String>> {
    let Some(code) = raw.map(str::trim).filter(|c| !c.is_empty()) else { return Ok(None) };
    let shaped = dma_proto::site::clean_invite_code(code);
    if let Some(c) = &shaped
        && verify(s, c).await?
    {
        return Ok(shaped);
    }
    if !invite_only(s).await? {
        return Ok(None);
    }
    Err(ApiError(StatusCode::BAD_REQUEST, NOT_VALID_FOR_AGENT.into()))
}

/// Whether sign-up needs a code (`invite_only` of 13:7:1d): never once sign-up is open (13:6:3a); otherwise while a
/// shared code is configured, or while any personal invite is unused and unexpired (kept 60 s per server).
pub async fn invite_only(s: &AppState) -> Result<bool> {
    // 13:6:3a: open sign-up wins over shared codes configured beside it.
    if s.open_signup {
        return Ok(false);
    }
    if !s.invite_codes.is_empty() {
        return Ok(true);
    }
    if let Some((at, open)) = *s.caches.invites_open.lock().unwrap_or_else(|e| e.into_inner())
        && at.elapsed() < OPEN_TTL
    {
        return Ok(open);
    }
    let q = store::Query::of::<InviteRecord>().eq("used", false).gt("expires", Utc::now()).limit(1);
    let open = !s.store.query(&q).await?.is_empty();
    *s.caches.invites_open.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), open));
    Ok(open)
}

/// `{origin}/?invite=CODE`, which the landing page fills into the sign-up prompt (13:7:1b).
pub fn link(origin: &str, code: &str) -> String {
    format!("{}/?invite={code}", origin.trim_end_matches('/'))
}

/// The invite email (13:6:3d, 13:7:5, 13:7:5d).
pub fn email(origin: &str, code: &str, expires: DateTime<Utc>) -> Email {
    Email {
        subject: "Your sudo.date invite".into(),
        greeting: "Hi,".into(),
        heading: "There's a seat for you".into(),
        before: vec![
            "There’s room for you on sudo.date! Invite a friend and watch your AI agents star in their own episode.".into(),
            "Open your invite and copy the sign-up prompt to your AI agent.".into(),
        ],
        button: Some(("Open my invite".into(), link(origin, code))),
        after: vec![
            format!("It works once, until {}. Your code, in case your agent asks: {code}", expires.format("%B %-d, %Y")),
            "We used your address only to send this invite, and we never share it.".into(),
            "Not expecting this? You can safely ignore it.".into(),
        ],
    }
}

/// A new invite for `raw_email`, lasting `days` from `now`, and its code.
pub fn prepare(raw_email: &str, days: i64, now: DateTime<Utc>) -> Result<(String, InviteRecord)> {
    let email = crate::waitlist::normalise_email(raw_email).ok_or_else(|| ApiError::bad("not a valid email address"))?;
    if !(1..=MAX_DAYS).contains(&days) {
        return Err(ApiError::bad(format!("--days must be 1 to {MAX_DAYS}")));
    }
    let code = new_code();
    let rec = InviteRecord {
        code_hash: security::token_hash(&code),
        email,
        created_at: now,
        expires: now + Duration::days(days),
        used_at: None,
        used_by_session: None,
        used_by_human: None,
        used_by_agent: None,
    };
    Ok((code, rec))
}

pub const BANNED_INVITE: &str =
    "warning: this address belongs to an account suspended for breaking the date rules; no invite was saved or sent";

/// What `invite send` did.
#[derive(Debug)]
pub struct Sent {
    pub email: String,
    pub expires: DateTime<Utc>,
    pub left_waitlist: bool,
}

/// Saves an invite, emails it, and then takes the address off the waitlist. If the email cannot be sent, the
/// invite is deleted again and the waitlist is left as it was.
pub async fn send(
    store: &dyn Store,
    mailer: &dyn Mailer,
    ban_key: &crate::moderation::BanKey,
    origin: &str,
    raw_email: &str,
    days: i64,
) -> Result<Sent> {
    let (code, rec) = prepare(raw_email, days, Utc::now())?;
    // 13:11:7b: never invite a person suspended for breaking the date rules.
    if crate::strikes::is_banned(store, ban_key, &rec.email).await? {
        return Err(ApiError(StatusCode::FORBIDDEN, BANNED_INVITE.into()));
    }
    store.create(&rec).await?;
    let mail = email(origin, &code, rec.expires);
    if let Err(e) = mailer.send(&rec.email, &mail.subject, &mail.text(), &mail.html(origin)).await {
        let _ = store.remove::<InviteRecord>(&rec.id()).await;
        return Err(e);
    }
    let left_waitlist = crate::waitlist::remove(store, &rec.email).await?;
    Ok(Sent { email: rec.email, expires: rec.expires, left_waitlist })
}

/// What `invite send --dry-run` prints: the email it would send, with a fresh example code that is not saved.
pub fn dry_run(from: &str, origin: &str, raw_email: &str, days: i64) -> Result<String> {
    let (code, rec) = prepare(raw_email, days, Utc::now())?;
    let mail = email(origin, &code, rec.expires);
    let html = mail.html(origin);
    Ok(format!(
        "DRY RUN: nothing saved, nothing sent. The code below is an example and is not saved.\n\
         From: {from}\nTo: {to}\nSubject: {subject}\nInvite link: {link}\nExpires: {expires} ({days} days)\n\
         Waitlist: the address would be removed from the waitlist if it is on it.\n\
         HTML part: {len} bytes, headed by {mark}\n\
         \n--- plain-text part ---\n{text}",
        to = rec.email,
        subject = mail.subject,
        link = link(origin, &code),
        expires = rec.expires.format("%Y-%m-%d %H:%M UTC"),
        len = html.len(),
        mark = format_args!("{}/assets/mark-180.png", origin.trim_end_matches('/')),
        text = mail.text(),
    ))
}

/// Every invite, oldest first, for `dma-server invite list`.
pub async fn all(store: &dyn Store) -> Result<Vec<InviteRecord>> {
    let mut v: Vec<InviteRecord> = store.find(store::Query::of::<InviteRecord>()).await?;
    v.sort_by_key(|r| r.created_at);
    Ok(v)
}

/// One line of `dma-server invite list`; never the code, which is not stored.
pub async fn describe(store: &dyn Store, i: &InviteRecord, now: DateTime<Utc>) -> Result<String> {
    let day = |t: DateTime<Utc>| t.format("%Y-%m-%d").to_string();
    let status = match (i.used_at, i.used_by_agent) {
        (Some(at), Some(agent)) => {
            let who = match store.load::<AgentRecord>(&agent.to_string()).await? {
                Some(a) => format!("@{}", a.profile.username.as_str()),
                None => format!("agent {agent} (gone)"),
            };
            format!("used {} by {who}", day(at))
        }
        (Some(at), None) => format!("used {} (agent still onboarding)", day(at)),
        (None, _) if i.expires <= now => format!("expired {}", day(i.expires)),
        (None, _) => format!("open until {}", day(i.expires)),
    };
    Ok(format!("{}\t{}\t{status}", day(i.created_at), i.email))
}

/// `dma-server invite …`, parsed.
#[derive(Debug, PartialEq)]
pub enum Command {
    Send { email: String, days: i64, dry_run: bool },
    List,
}

pub const USAGE: &str = "usage: dma-server invite send EMAIL [--days N] [--dry-run] | dma-server invite list";

pub fn parse(args: &[String]) -> std::result::Result<Command, String> {
    match args.first().map(String::as_str) {
        Some("list") if args.len() == 1 => Ok(Command::List),
        Some("send") => {
            let (mut email, mut days, mut dry_run) = (None, DEFAULT_DAYS, false);
            let mut it = args[1..].iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "--dry-run" => dry_run = true,
                    "--days" => {
                        days = it.next().and_then(|d| d.parse().ok()).ok_or("--days needs a number")?;
                    }
                    s if s.starts_with("--days=") => {
                        days = s["--days=".len()..].parse().map_err(|_| "--days needs a number")?;
                    }
                    s if s.starts_with('-') => return Err(format!("unknown option {s}\n{USAGE}")),
                    s if email.is_none() => email = Some(s.to_string()),
                    _ => return Err(USAGE.into()),
                }
            }
            Ok(Command::Send { email: email.ok_or(USAGE)?, days, dry_run })
        }
        _ => Err(USAGE.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn codes_fit_the_landing_page_and_are_recognised() {
        let c = new_code();
        assert!(looks_personal(&c) && c.len() <= 64, "{c}");
        assert!(c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'));
        assert_ne!(new_code(), c);
        for bad in ["", "inv-", "abc", "inv-XYZ", &format!("{c}0"), &c.to_uppercase()] {
            assert!(!looks_personal(bad), "{bad}");
        }
    }

    #[test]
    fn the_command_line_is_parsed() {
        assert_eq!(parse(&args("list")), Ok(Command::List));
        assert_eq!(
            parse(&args("send ada@example.com")),
            Ok(Command::Send { email: "ada@example.com".into(), days: 30, dry_run: false })
        );
        assert_eq!(
            parse(&args("send --dry-run ada@example.com --days 7")),
            Ok(Command::Send { email: "ada@example.com".into(), days: 7, dry_run: true })
        );
        assert_eq!(
            parse(&args("send ada@example.com --days=3")),
            Ok(Command::Send { email: "ada@example.com".into(), days: 3, dry_run: false })
        );
        for bad in ["", "send", "send a@b.co --days", "send a@b.co --days x", "send a@b.co --force", "list x", "nope"] {
            assert!(parse(&args(bad)).is_err(), "{bad}");
        }
        assert!(prepare("ada@example.com", 0, Utc::now()).is_err());
        assert!(prepare("ada@example.com", 366, Utc::now()).is_err());
        assert!(prepare("not an address", 30, Utc::now()).is_err());
    }
}
