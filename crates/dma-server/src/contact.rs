// Implements 14:2:1r
// Implements 13:2:7, 13:2:7c, 13:7:3h, 13:12:1b, 13:12:1c, 13:12:1d, 13:11:7b, 13:12:5b — the human's private contact
// changed after activation: a new email address or mobile number is saved only once a code sent to it comes back,
// and its sign-in lookup moves with it.
use crate::brand::Email;
use crate::store::{ContactCardRecord, ContactChangeRecord, LoginEmailRecord, LoginPhoneRecord, StoreExt, TxExt};
use crate::twilio::Check;
use crate::*;

/// How long an emailed code works (13:2:7c).
pub const CODE_MINUTES: i64 = 15;
/// Wrong tries that remove an emailed code (13:2:7c).
pub const CODE_TRIES: u32 = 5;
/// Emailed codes a human may be sent per hour on one server (13:2:7c).
pub const SENDS_PER_HOUR: u32 = 5;
pub const WRONG_CODE: &str = "that code is wrong or has expired; call update_contact again without code to send a new one";
const CODE_PURPOSE: &str = "contact-code";

/// What one call asks to change about the address or the number.
enum Change {
    None,
    Remove,
    New(String),
}

fn change(v: &Option<String>) -> Change {
    match v.as_deref().map(str::trim) {
        None => Change::None,
        Some("") => Change::Remove,
        Some(x) => Change::New(x.to_string()),
    }
}

/// `a***@example.com`.
pub fn mask_email(e: &str) -> String {
    match e.split_once('@') {
        Some((local, domain)) => format!("{}***@{domain}", local.chars().next().unwrap_or('*')),
        None => "***".into(),
    }
}

fn view(c: &HumanContactCard, include_phone: bool) -> PrivateContactView {
    PrivateContactView { full_name: c.full_name.clone(), email: c.email.clone(), phone: if include_phone { c.phone.clone() } else { None } }
}

fn code_hash(s: &AppState, email_hash: &str, code: &str) -> String {
    s.ban_key.keyed_hash(CODE_PURPOSE, &format!("{email_hash}:{code}"))
}

fn new_code() -> String {
    use rand::Rng;
    format!("{:06}", rand::rngs::OsRng.gen_range(0..1_000_000u32))
}

/// Digits only, 4 to 10 of them, or `None`.
fn clean_code(raw: &str) -> Option<String> {
    let c: String = raw.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    ((4..=10).contains(&c.len()) && c.chars().all(|c| c.is_ascii_digit())).then_some(c)
}

async fn card_of(s: &AppState, h: HumanId) -> Result<HumanContactCard> {
    let r: ContactCardRecord = s.store.load(&h.to_string()).await?.ok_or_else(ApiError::internal)?;
    s.cipher.decrypt(h.0, &r.encrypted)
}

/// The email with the code for a new address (13:2:7c, 13:7:5d).
pub fn code_email(code: &str) -> Email {
    Email {
        subject: format!("Your sudo.date code to confirm this address: {code}"),
        greeting: "Hi,".into(),
        heading: "Confirm your new email address".into(),
        before: vec![format!(
            "Your code is {code}. Give it to your AI agent in your chat, and it will switch your sudo.date account to this address. The code works within {CODE_MINUTES} minutes."
        )],
        button: None,
        after: vec!["If you didn't ask for this, ignore this email; nothing changes without the code.".into()],
    }
}

/// The notice to the address that was replaced (13:2:7c).
pub fn changed_email(new_masked: &str) -> Email {
    Email {
        subject: "Your sudo.date email address was changed".into(),
        greeting: "Hi,".into(),
        heading: "Your email address was changed".into(),
        before: vec![format!(
            "Your sudo.date account now uses {new_masked} for sign-in links and notices. This address no longer signs in."
        )],
        button: None,
        after: vec!["If you didn't ask for this, tell your AI agent at once, or sign in by text if you have a number on file and delete the account from your account page.".into()],
    }
}

/// MCP `update_contact` (13:2:7c).
pub(crate) async fn update_for_agent(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Json(u): Json<UpdateContact>,
) -> Result<Json<ContactUpdated>> {
    // 2:4:1a: any words given are kept; none is the agent's own choice.
    let quote: String = u.human_confirmation.trim().chars().take(2000).collect();
    let quote = if quote.chars().count() < 2 { "the agent's own choice".to_string() } else { quote };
    let agent = db::agent_req(&s, a).await?;
    crate::strikes::ensure_active(&agent)?;
    let h = agent.human;
    let full_name = match u.full_name.as_deref().map(str::trim) {
        Some(n) if n.is_empty() || n.chars().count() > 100 => {
            return Err(ApiError::bad("full_name must be 1 to 100 characters"));
        }
        other => other.map(str::to_string),
    };
    let (email, phone) = (change(&u.email), change(&u.phone));
    if matches!(email, Change::New(_)) && matches!(phone, Change::New(_)) {
        return Err(ApiError::bad("change the email or the phone, one per call; each is confirmed with its own code"));
    }
    let card = card_of(&s, h).await?;
    // Normalised, and dropped when it is already the one on file.
    let email = match email {
        Change::New(e) => {
            let e = crate::waitlist::normalise_email(&e).ok_or_else(|| ApiError::bad("email must be an email address"))?;
            if crate::waitlist::normalise_email(&card.email).as_deref() == Some(e.as_str()) { Change::None } else { Change::New(e) }
        }
        other => other,
    };
    let phone = match phone {
        Change::New(p) => {
            let p = phone::normalise(&p).ok_or_else(|| ApiError::bad(phone::BAD_FORMAT))?;
            if card.phone.as_deref().and_then(phone::normalise).as_deref() == Some(p.as_str()) { Change::None } else { Change::New(p) }
        }
        other => other,
    };
    // 13:11:7b, 13:12:5b: a suspended person's address or number is refused, as at onboarding.
    if let Change::New(e) = &email
        && crate::strikes::is_banned(&*s.store, &s.ban_key, e).await?
    {
        return Err(crate::strikes::banned());
    }
    if let Change::New(p) = &phone
        && phone::is_banned(&*s.store, &s.ban_key, p).await?
    {
        return Err(phone::banned());
    }
    let code = u.code.as_deref().map(str::trim).filter(|c| !c.is_empty());
    // Without a code a new address or number gets one; nothing about it is saved yet.
    let mut pending = None;
    if code.is_none() {
        if let Change::New(e) = &email {
            pending = Some(("email", mask_email(e), send_email_code(&s, h, e).await?));
        } else if let Change::New(p) = &phone {
            pending = Some(("phone", phone::mask(p), send_phone_code(&s, h, p).await?));
        }
    }
    // With a code, it must prove the new address or number.
    let mut proven_email = None;
    let mut proven_phone = None;
    if let Some(code) = code {
        let code = clean_code(code).ok_or_else(|| ApiError::bad(WRONG_CODE))?;
        match (&email, &phone) {
            (Change::New(e), _) => {
                check_email_code(&s, h, e, &code).await?;
                proven_email = Some(e.clone());
            }
            (_, Change::New(p)) => {
                match phone::sms(&s)?.check_code(p, &code).await? {
                    Check::Approved => {}
                    Check::Rejected => return Err(ApiError::bad(WRONG_CODE)),
                    Check::TooManyTries => {
                        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "too many wrong codes; call update_contact again without code to send a new one".into()));
                    }
                }
                proven_phone = Some(p.clone());
            }
            _ => return Err(ApiError::bad("code goes with the new email or phone it was sent to")),
        }
    }
    let remove_email = matches!(email, Change::Remove);
    let remove_phone = matches!(phone, Change::Remove);
    let include_phone = proven_phone.is_some();
    let nothing = full_name.is_none() && proven_email.is_none() && proven_phone.is_none() && !remove_email && !remove_phone;
    if nothing {
        let card = view(&card, false);
        return Ok(Json(match pending {
            Some((kind, to, message)) => ContactUpdated { private_contact: card, pending: Some(kind.into()), sent_to: Some(to), message },
            None => ContactUpdated {
                private_contact: card,
                pending: None,
                sent_to: None,
                message: "Nothing changed: that is already your human's contact.".into(),
            },
        }));
    }
    let (s2, full_name, proven_email, proven_phone, quote) = (&s, &full_name, &proven_email, &proven_phone, &quote);
    let (old, new) = store::transact(&*s.store, txn!(tx => {
        let rec: ContactCardRecord = tx.load(&h.to_string()).await?.ok_or_else(ApiError::internal)?;
        let old = s2.cipher.decrypt(h.0, &rec.encrypted)?;
        let mut c = old.clone();
        if let Some(n) = full_name {
            c.full_name = n.clone();
        }
        if let Some(e) = proven_email {
            c.email = e.clone();
        } else if remove_email {
            c.email = String::new();
        }
        if let Some(p) = proven_phone {
            c.phone = Some(p.clone());
        } else if remove_phone {
            c.phone = None;
        }
        // A human always keeps one way to sign in.
        if !c.email.contains('@') && c.phone.as_deref().is_none_or(|p| p.trim().is_empty()) {
            return Err(ApiError::bad(
                "your human needs an email address or a phone number on file to sign in; add the other first",
            ));
        }
        // 13:7:3h, 13:12:1d: the sign-in lookups follow the card.
        if c.email != old.email {
            // 13:7:3n: the exact entry and any pre-2026-12-10 normalised one that names this human.
            let old_keys = [
                crate::login_link::email_hash(s2, &old.email),
                crate::login_link::legacy_hash_with(&s2.ban_key, &old.email),
            ];
            for oh in old_keys.into_iter().flatten() {
                let found: Option<LoginEmailRecord> = tx.load(&oh).await?;
                if found.is_some_and(|f| f.human_id == h) {
                    tx.remove::<LoginEmailRecord>(&oh);
                }
            }
            if let Some(r) = crate::login_link::record(s2, h, &c.email) {
                tx.save(&r)?;
                tx.remove::<ContactChangeRecord>(&h.to_string());
            }
        }
        if c.phone != old.phone {
            if let Some(oh) = old.phone.as_deref().and_then(|p| phone::login_hash(s2, p)) {
                let found: Option<LoginPhoneRecord> = tx.load(&oh).await?;
                if found.is_some_and(|f| f.human_id == h) {
                    tx.remove::<LoginPhoneRecord>(&oh);
                }
            }
            if let Some(r) = c.phone.as_deref().and_then(|p| phone::login_record(s2, h, p)) {
                tx.save(&r)?;
            }
        }
        tx.save(&ContactCardRecord { human_id: h, encrypted: s2.cipher.encrypt(h.0, &c)? })?;
        tx.create(&store::ConsentRecord {
            id: uuid::Uuid::new_v4(),
            agent_id: a,
            human_id: h,
            kind: "update_contact".into(),
            quoted_text: quote.clone(),
            created_at: Utc::now(),
        })?;
        Ok((old, c))
    }))
    .await?;
    // The address that was replaced hears about it.
    if old.email.contains('@') && old.email != new.email
        && let Some(mailer) = s.mailer.clone()
    {
        let notice = changed_email(&if new.email.is_empty() { "no email address".to_string() } else { mask_email(&new.email) });
        if let Err(e) = mailer.send(&old.email, &notice.subject, &notice.text(), &notice.html(&s.public_origin)).await {
            tracing::warn!("contact change notice not sent: {}", e.1);
        }
    }
    let mut message = "Saved. Your human's contact is updated; it is used only for sign-in and notices.".to_string();
    let (pending_kind, sent_to) = match pending {
        Some((kind, to, m)) => {
            message.push(' ');
            message.push_str(&m);
            (Some(kind.to_string()), Some(to))
        }
        None => (None, None),
    };
    Ok(Json(ContactUpdated { private_contact: view(&new, include_phone), pending: pending_kind, sent_to, message }))
}

/// Emails a code to a new address and keeps its hash (13:2:7c); the message for the agent.
async fn send_email_code(s: &AppState, h: HumanId, email: &str) -> Result<String> {
    let hash = crate::login_link::email_hash(s, email).ok_or_else(|| ApiError::bad("email must be an email address"))?;
    if !s.site.allow("contact-email-code", &h.to_string(), SENDS_PER_HOUR, std::time::Duration::from_secs(3600)) {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "too many codes sent; wait a while and try again".into()));
    }
    let mailer = s.mailer.clone().ok_or_else(|| ApiError::unavailable("email isn't available right now; try again later"))?;
    let code = new_code();
    s.store
        .save(&ContactChangeRecord {
            human_id: h,
            email_hash: hash.clone(),
            code_hash: code_hash(s, &hash, &code),
            tries: 0,
            expires_at: Utc::now() + Duration::minutes(CODE_MINUTES),
        })
        .await?;
    let mail = code_email(&code);
    if let Err(e) = mailer.send(email, &mail.subject, &mail.text(), &mail.html(&s.public_origin)).await {
        crate::alerts::notify(s, crate::alerts::EMAIL_SEND_FAILED, &format!("A contact-change code was not sent: {}", e.1)).await;
        return Err(e);
    }
    Ok(format!(
        "We've emailed a 6-digit code to {}. Ask your human for it, then call update_contact again with the same email and the code. It works for {CODE_MINUTES} minutes; until then the old address stays.",
        mask_email(email)
    ))
}

/// Texts a code to a new number with the checks and limits of onboarding (13:12:1b, 13:12:1c).
async fn send_phone_code(s: &AppState, h: HumanId, p: &str) -> Result<String> {
    let sms = phone::sms(s)?;
    if !phone::take_send(s, p, Some(h)).await? {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, phone::TOO_MANY_SENDS.into()));
    }
    if !sms.line_type(p).await?.textable() {
        return Err(ApiError::bad(phone::NOT_MOBILE));
    }
    sms.send_code(p).await?;
    Ok(format!(
        "We've texted a 6-digit code to {}. Ask your human for it, then call update_contact again with the same phone and the code. It works for {} minutes; until then the old number stays.",
        phone::mask(p),
        phone::CODE_MINUTES
    ))
}

/// Checks an emailed code against the pending change for this address; a wrong one counts a try.
async fn check_email_code(s: &AppState, h: HumanId, email: &str, code: &str) -> Result<()> {
    let hash = crate::login_link::email_hash(s, email).ok_or_else(|| ApiError::bad(WRONG_CODE))?;
    let want = code_hash(s, &hash, code);
    let (id, hash, want) = (h.to_string(), &hash, &want);
    let id = &id;
    let ok = store::transact(&*s.store, txn!(tx => {
        let Some(mut p): Option<ContactChangeRecord> = tx.load(id).await? else { return Ok(false) };
        if p.expires_at <= Utc::now() || &p.email_hash != hash {
            return Ok(false);
        }
        if &p.code_hash == want {
            return Ok(true);
        }
        p.tries += 1;
        if p.tries >= CODE_TRIES {
            tx.remove::<ContactChangeRecord>(id);
        } else {
            tx.save(&p)?;
        }
        Ok(false)
    }))
    .await?;
    if ok { Ok(()) } else { Err(ApiError::bad(WRONG_CODE)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn masks_and_codes() {
        assert_eq!(mask_email("maya@example.com"), "m***@example.com");
        assert_eq!(clean_code(" 123-456 ").as_deref(), Some("123456"));
        assert_eq!(clean_code("12"), None);
        assert_eq!(clean_code("12ab56"), None);
        assert!(matches!(change(&Some("  ".into())), Change::Remove));
        assert!(matches!(change(&None), Change::None));
    }
}
