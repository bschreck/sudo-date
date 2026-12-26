// Implements 13:6:3f, 13:7:12c, 13:7:3, 13:7:3h, 13:7:3m, 13:7:3n, 13:7:5d, 13:13:4b, 13:7:6, 13:7:6a, 13:7:6b, 13:7:6e — the account page's emailed sign-in link and
// code: a keyed lookup of the contact card's address, the same single-use link as `get_account_link`, a 6-digit code
// typed on the page that asked, one answer for every address, and an email telling an address with no account so.
use crate::brand::Email;
use crate::site::{LOGIN_LINK_MINUTES, client_addr};
use crate::store::{ContactCardRecord, LoginCodeRecord, LoginEmailRecord, PendingSignupRecord, SignupCodeRecord, StoreExt, TxExt};
use crate::*;

/// Requests a client address may make per window (13:7:3h).
pub const PER_CLIENT: u32 = 5;
/// Requests one email address may receive per window (13:7:3h).
pub const PER_ADDRESS: u32 = 3;
/// Requests all spellings of one mailbox (`+tag`s, Gmail's dots) may receive per window (13:7:3h, 13:7:3n).
pub const PER_MAILBOX: u32 = 10;
pub const WINDOW: std::time::Duration = std::time::Duration::from_secs(3600);
/// The answer to every well-formed request from the account page, where every address gets a code (13:7:3h, 13:7:12c).
pub const SENT: &str = "We've emailed you a sign-in code";
/// The answer to every well-formed request from a consent page, where an address with no account gets no code (13:13:4b).
pub const SENT_CONSENT: &str = "If that address has an account, we've emailed it a sign-in code";
/// The subject of the email to an address with no account (13:7:3m).
pub const NO_ACCOUNT_SUBJECT: &str = "No sudo.date account for this address yet";
/// The purpose mixed into the keyed hash of the exact address (13:7:3h, 13:7:3n), so it never equals the ban hash
/// of 13:11:7a.
const PURPOSE: &str = "login-exact";
/// The purpose of the lookups written before 2026-12-10, over the normalised address (13:7:3n).
const LEGACY_PURPOSE: &str = "login";
/// Code checks a client address may make per window (13:7:6b).
pub const CODE_CHECKS_PER_CLIENT: u32 = 10;
/// Wrong tries that remove a code (13:7:6b).
pub const CODE_TRIES: u32 = 5;
/// The answer to every code that does not sign in (13:7:6b).
pub const CODE_WRONG: &str = "that code is wrong or has expired; ask for a new one";
/// The purpose of a code's keyed hash (13:7:6a).
const CODE_PURPOSE: &str = "login-code";
/// The purpose of a sign-up code's keyed hash (13:7:12c).
const SIGNUP_CODE_PURPOSE: &str = "signup-code";
/// Set once a server has written the exact lookup of every contact card's address (13:7:3n).
const BACKFILLED: &str = "login_emails_v2";

/// The lookup hash of the exact address (trimmed and lowercased, `+tag` and dots kept), or `None` when it is not one
/// (13:7:3n).
pub fn email_hash(s: &AppState, email: &str) -> Option<String> {
    hash_with(&s.ban_key, email)
}
/// `email_hash` with a key of its own, for the operator CLI (13:5:4b).
pub fn hash_with(key: &crate::moderation::BanKey, email: &str) -> Option<String> {
    crate::waitlist::normalise_email(email).map(|e| key.keyed_hash(PURPOSE, &e))
}
/// The pre-2026-12-10 lookup hash, over the normalised address (`+tag` cut, Gmail's dots removed); read only by the
/// guarded transition of `human_for` and the backfill, and the key of the per-address limit (13:7:3n).
pub fn legacy_hash_with(key: &crate::moderation::BanKey, email: &str) -> Option<String> {
    key.purpose_hash(LEGACY_PURPOSE, email)
}

/// The address on a human's contact card, trimmed and lowercased, with the card's own spelling (trimmed), if they
/// have a card and it holds an address.
async fn card_address(s: &AppState, h: HumanId) -> Result<Option<(String, String)>> {
    let Some(card) = s.store.load::<ContactCardRecord>(&h.to_string()).await? else { return Ok(None) };
    let on_card = s.cipher.decrypt(h.0, &card.encrypted)?.email;
    Ok(crate::waitlist::normalise_email(&on_card).map(|a| (a, on_card.trim().to_string())))
}

/// 13:7:3n: the human an address signs in to and the address on their card as written there, which equals `address`
/// exactly once both are trimmed and lowercased. The exact lookup first; failing an exact entry, the legacy normalised one, which is then
/// written as an exact entry. Either is accepted only when the named human's card has exactly this address, so a
/// sign-in never reaches a human whose address differs.
pub async fn human_for(s: &AppState, address: &str) -> Result<Option<(HumanId, String)>> {
    let Some(address) = crate::waitlist::normalise_email(address) else { return Ok(None) };
    let Some(exact) = email_hash(s, &address) else { return Ok(None) };
    if let Some(found) = s.store.load::<LoginEmailRecord>(&exact).await? {
        let on_card = card_address(s, found.human_id).await?.filter(|(a, _)| *a == address);
        return Ok(on_card.map(|(_, written)| (found.human_id, written)));
    }
    let Some(legacy) = legacy_hash_with(&s.ban_key, &address) else { return Ok(None) };
    let Some(found) = s.store.load::<LoginEmailRecord>(&legacy).await? else { return Ok(None) };
    let h = found.human_id;
    let Some((_, written)) = card_address(s, h).await?.filter(|(a, _)| *a == address) else { return Ok(None) };
    let exact = &exact;
    let wrote = store::transact(&*s.store, txn!(tx => {
        if let Some(l) = tx.load::<LoginEmailRecord>(exact).await? {
            return Ok(l.human_id == h);
        }
        tx.save(&LoginEmailRecord { email_hash: exact.clone(), human_id: h })?;
        Ok(true)
    }))
    .await?;
    Ok(wrote.then_some((h, written)))
}

/// 13:7:6e: after a sign-in that proved the mailbox behind `email_hash` (an emailed code or link, or a verified
/// Google or Facebook email), the account email becomes the contact card's address, when that lookup names this
/// human, the card's address still has that lookup hash, the account email is a placeholder or no longer a sign-in
/// address of this human, and no other human has it. Returns whether it changed.
pub async fn record_account_email(s: &AppState, human: HumanId, email_hash: &str) -> Result<bool> {
    if s.store.load::<LoginEmailRecord>(email_hash).await?.is_none_or(|l| l.human_id != human) {
        return Ok(false);
    }
    let Some(card) = s.store.load::<ContactCardRecord>(&human.to_string()).await? else { return Ok(false) };
    let on_card = s.cipher.decrypt(human.0, &card.encrypted)?.email;
    let Some(address) = crate::waitlist::normalise_email(&on_card) else { return Ok(false) };
    if hash_with(&s.ban_key, &address).as_deref() != Some(email_hash) || crate::comp::is_placeholder(&address) {
        return Ok(false);
    }
    let (address, key) = (&address, &s.ban_key);
    store::transact(&*s.store, txn!(tx => {
        let Some(mut h): Option<store::HumanRecord> = tx.load(&human.to_string()).await? else { return Ok(false) };
        if h.email == *address {
            return Ok(false);
        }
        if !crate::comp::is_placeholder(&h.email) {
            // A real account email stays while it is still one this human signs in with.
            let mine = match hash_with(key, &h.email) {
                Some(hash) => tx.load::<LoginEmailRecord>(&hash).await?.is_some_and(|l| l.human_id == human),
                None => false,
            };
            if mine {
                return Ok(false);
            }
        }
        let taken: Vec<store::HumanRecord> =
            tx.find(store::Query::of::<store::HumanRecord>().eq("email", address.as_str())).await?;
        if taken.iter().any(|o| o.id != human) {
            return Ok(false);
        }
        h.email = address.clone();
        tx.save(&h)?;
        Ok(true)
    }))
    .await
}
/// `record_account_email` after a sign-in; a failure is logged and never stops the sign-in (13:7:6e).
pub async fn after_sign_in(s: &AppState, human: HumanId, email_hash: Option<&str>) {
    let Some(hash) = email_hash else { return };
    match record_account_email(s, human, hash).await {
        Ok(true) => {
            tracing::info!(%human, "account email recorded from a proven sign-in");
            // 13:17:2b: a proven address may count this human's referral.
            crate::referrals::check_quietly(s, human).await;
        }
        Ok(false) => {}
        Err(e) => tracing::warn!(%human, error = %e.1, "account email not recorded"),
    }
}

/// The lookup record for a contact card's address, written with the card at activation (13:2:1b).
pub fn record(s: &AppState, h: HumanId, email: &str) -> Option<LoginEmailRecord> {
    email_hash(s, email).map(|email_hash| LoginEmailRecord { email_hash, human_id: h })
}

/// `POST /api/v1/site/login-link`: the same answer whether or not the address has an account; the lookup and the
/// email happen after the answer, so its timing says nothing either.
pub(crate) async fn request(
    State(s): State<AppState>,
    h: HeaderMap,
    Json(r): Json<SiteLoginLinkRequest>,
) -> Result<Json<SiteLoginLinkSent>> {
    // The answer depends only on the page, never on the address.
    let consent = r.oauth_request.as_deref().is_some_and(|t| !t.is_empty());
    let sent = || Json(SiteLoginLinkSent { ok: true, message: if consent { SENT_CONSENT } else { SENT }.into() });
    if !s.site.allow("login-link", &client_addr(&h), PER_CLIENT, WINDOW) {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "too many tries; please wait a while".into()));
    }
    if !r.website.trim().is_empty() {
        return Ok(sent());
    }
    let email = crate::waitlist::normalise_email(&r.email).ok_or_else(|| ApiError::bad("please enter a valid email address"))?;
    let Some(hash) = email_hash(&s, &email) else {
        return Err(ApiError::bad("please enter a valid email address"));
    };
    // 13:7:3h, 13:7:3n: and the mailbox, so plus-addresses and dotted spellings cannot multiply one inbox's budget.
    let mailbox = legacy_hash_with(&s.ban_key, &email).unwrap_or_else(|| hash.clone());
    if !s.site.allow("login-link-address", &hash, PER_ADDRESS, WINDOW)
        || !s.site.allow("login-link-mailbox", &mailbox, PER_MAILBOX, WINDOW)
    {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "too many tries; please wait a while".into()));
    }
    // 13:13:4b: a link that returns to a pending connection request, which must still be live.
    let back = match r.oauth_request.as_deref().filter(|t| !t.is_empty()) {
        Some(t) => Some(ConsentReturn { request: t.to_string(), app: crate::oauth::live_request(&s, t).await?.client_name }),
        None => None,
    };
    let state = s.clone();
    tokio::spawn(async move {
        if let Err(e) = send_if_known_to(&state, &email, &hash, back.as_ref()).await {
            tracing::warn!("account sign-in link not sent: {}", e.1);
        }
    });
    Ok(sent())
}

/// A pending connection the emailed link returns to (13:13:4b): its request token and the app's name.
pub struct ConsentReturn {
    pub request: String,
    pub app: String,
}

/// Creates and emails the link when the address belongs to a human, or tells an address with no account so (13:7:3m);
/// returns whether a sign-in link was sent.
pub async fn send_if_known(s: &AppState, typed: &str, hash: &str) -> Result<bool> {
    send_if_known_to(s, typed, hash, None).await
}
/// As `send_if_known`, with the link returning to a connection request when `back` names one.
pub async fn send_if_known_to(s: &AppState, typed: &str, hash: &str, back: Option<&ConsentReturn>) -> Result<bool> {
    // 13:11:7b: a suspended person's address is answered like any other, and nothing is sent, account or not.
    if crate::strikes::is_banned(&*s.store, &s.ban_key, typed).await? {
        return Ok(false);
    }
    // 13:7:3n: never to an address that is not on file: the card's own address, exactly the one typed.
    let Some((h, to)) = human_for(s, typed).await? else {
        // 13:7:12c: from the account page, a code and link that lead into creating the account; from a consent
        // page, which creates the account itself, the no-account email of 13:7:3m.
        match back {
            Some(_) => send_no_account(s, typed, back).await?,
            None => send_signup(s, typed, hash).await?,
        }
        return Ok(false);
    };
    if email_hash(s, &to).as_deref() != Some(hash) {
        return Ok(false);
    }
    let Some(mailer) = s.mailer.clone() else {
        return Ok(false);
    };
    let token = security::random_token("dma_login_");
    let expires_at = Utc::now() + Duration::minutes(LOGIN_LINK_MINUTES);
    let link_hash = security::token_hash(&token);
    // 13:7:6e: the link keeps the lookup hash of the address it goes to, so using it records the account email.
    s.store
        .create(&store::SiteLoginRecord {
            token_hash: link_hash.clone(),
            human_id: h,
            expires_at,
            email_hash: Some(hash.to_string()),
        })
        .await?;
    // 13:7:6a: the code beside the link; a newer email replaces it.
    let code = new_code();
    s.store
        .save(&LoginCodeRecord {
            email_hash: hash.to_string(),
            human_id: h,
            code_hash: code_hash(s, hash, &code),
            link_hash,
            tries: 0,
            expires_at,
        })
        .await?;
    let mail = match back {
        Some(b) => consent_email(&s.public_origin, &token, &code, b),
        None => email(&s.public_origin, &token, &code),
    };
    if let Err(e) = mailer.send(&to, &mail.subject, &mail.text(), &mail.html(&s.public_origin)).await {
        // 13:10:1e
        crate::alerts::notify(s, crate::alerts::EMAIL_SEND_FAILED, &format!("An account sign-in email was not sent: {}", e.1)).await;
        return Err(e);
    }
    Ok(true)
}

/// 13:7:12c: an address with no account gets a sign-up code and link, which only its inbox's owner can use; a newer
/// email replaces both.
async fn send_signup(s: &AppState, typed: &str, hash: &str) -> Result<()> {
    let Some(mailer) = s.mailer.clone() else {
        return Ok(());
    };
    let (token, pending) = crate::signup::new_pending(s, typed, None, LOGIN_LINK_MINUTES)?;
    let code = new_code();
    let rec = SignupCodeRecord {
        email_hash: hash.to_string(),
        code_hash: signup_code_hash(s, hash, &code),
        link_hash: pending.token_hash.clone(),
        tries: 0,
        expires_at: pending.expires_at,
    };
    let (rec, pending) = (&rec, &pending);
    store::transact(&*s.store, txn!(tx => {
        if let Some(old) = tx.load::<SignupCodeRecord>(&rec.email_hash).await? {
            tx.remove::<PendingSignupRecord>(&old.link_hash);
        }
        tx.create(pending)?;
        tx.save(rec)?;
        Ok(())
    }))
    .await?;
    let mail = signup_email(&s.public_origin, &token, &code);
    if let Err(e) = mailer.send(typed, &mail.subject, &mail.text(), &mail.html(&s.public_origin)).await {
        // 13:10:1e
        crate::alerts::notify(s, crate::alerts::EMAIL_SEND_FAILED, &format!("A sign-up email was not sent: {}", e.1)).await;
        return Err(e);
    }
    Ok(())
}

/// 13:7:3m: an address with no account is told so, at the address typed, with nothing stored and nothing to sign in with.
async fn send_no_account(s: &AppState, typed: &str, back: Option<&ConsentReturn>) -> Result<()> {
    let Some(mailer) = s.mailer.clone() else {
        return Ok(());
    };
    let mail = no_account_email(&s.public_origin, back);
    if let Err(e) = mailer.send(typed, &mail.subject, &mail.text(), &mail.html(&s.public_origin)).await {
        // 13:10:1e
        crate::alerts::notify(s, crate::alerts::EMAIL_SEND_FAILED, &format!("A no-account email was not sent: {}", e.1)).await;
        return Err(e);
    }
    Ok(())
}

/// Six digits from the operating system's random source (13:7:6a).
fn new_code() -> String {
    use rand::Rng;
    format!("{:06}", rand::rngs::OsRng.gen_range(0..1_000_000u32))
}
/// A code's keyed hash, bound to the address it was sent to (13:7:6a).
fn code_hash(s: &AppState, email_hash: &str, code: &str) -> String {
    s.ban_key.keyed_hash(CODE_PURPOSE, &format!("{email_hash}:{code}"))
}
/// A sign-up code's keyed hash, bound to the address it was sent to (13:7:12c).
fn signup_code_hash(s: &AppState, email_hash: &str, code: &str) -> String {
    s.ban_key.keyed_hash(SIGNUP_CODE_PURPOSE, &format!("{email_hash}:{code}"))
}
/// The subject of the sign-up email (13:7:12c).
pub fn signup_subject(code: &str) -> String {
    format!("Your sudo.date code: {code}")
}
/// The paragraph that gives the code (13:7:6a).
fn code_line(code: &str) -> String {
    format!(
        "Your sign-in code is {code}. Type it on the sudo.date page where you asked, to sign in right there; that matters if you asked from inside another app, because the button below may open a different browser. The code works once, within {LOGIN_LINK_MINUTES} minutes."
    )
}
fn subject(code: &str) -> String {
    format!("Your sudo.date sign-in code: {code}")
}

/// What one code check found (13:7:6b).
enum Checked {
    Signed(DateTime<Utc>, HumanId),
    /// 13:7:12c: a sign-up code proved a mailbox with no account.
    Signup,
    Wrong,
}

/// `POST /api/v1/site/login-code` (13:7:6b): the emailed code signs in on the page that asked for it.
pub(crate) async fn verify_code(
    State(s): State<AppState>,
    h: HeaderMap,
    Json(r): Json<SiteLoginCodeRequest>,
) -> Result<Json<SiteSession>> {
    if !s.site.allow("login-code", &client_addr(&h), CODE_CHECKS_PER_CLIENT, WINDOW) {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "too many tries; please wait a while".into()));
    }
    let email = crate::waitlist::normalise_email(&r.email).ok_or_else(|| ApiError::bad("please enter a valid email address"))?;
    let hash = email_hash(&s, &email).ok_or_else(|| ApiError::bad("please enter a valid email address"))?;
    let wrong = || ApiError(StatusCode::UNAUTHORIZED, CODE_WRONG.into());
    let code: String = r.code.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
        return Err(wrong());
    }
    let typed = code_hash(&s, &hash, &code);
    let typed_signup = signup_code_hash(&s, &hash, &code);
    let (signup_token, signup) = crate::signup::new_pending(&s, &email, None, LOGIN_LINK_MINUTES)?;
    let session_token = security::random_token("dma_site_");
    let (hash, typed, session_hash, typed_signup, signup) =
        (&hash, &typed, &security::token_hash(&session_token), &typed_signup, &signup);
    // Read, counted or used, and the session created in one transaction (12:1:2e), so a code works once.
    let checked = store::transact(&*s.store, txn!(tx => {
        let Some(mut found) = tx.load::<LoginCodeRecord>(hash).await? else {
            // 13:7:12c: no sign-in code; the address's sign-up code, checked the same way.
            let Some(mut found) = tx.load::<SignupCodeRecord>(hash).await? else {
                return Ok(Checked::Wrong);
            };
            if found.expires_at <= Utc::now() {
                tx.remove::<SignupCodeRecord>(hash);
                return Ok(Checked::Wrong);
            }
            if found.code_hash != *typed_signup {
                found.tries += 1;
                if found.tries >= CODE_TRIES {
                    tx.remove::<SignupCodeRecord>(hash);
                } else {
                    tx.save(&found)?;
                }
                return Ok(Checked::Wrong);
            }
            tx.remove::<SignupCodeRecord>(hash);
            tx.remove::<PendingSignupRecord>(&found.link_hash);
            tx.create(signup)?;
            return Ok(Checked::Signup);
        };
        let now = Utc::now();
        if found.expires_at <= now {
            tx.remove::<LoginCodeRecord>(hash);
            return Ok(Checked::Wrong);
        }
        if found.code_hash != *typed {
            found.tries += 1;
            if found.tries >= CODE_TRIES {
                tx.remove::<LoginCodeRecord>(hash);
            } else {
                tx.save(&found)?;
            }
            return Ok(Checked::Wrong);
        }
        tx.remove::<LoginCodeRecord>(hash);
        tx.remove::<store::SiteLoginRecord>(&found.link_hash);
        let expires_at = now + Duration::days(crate::site::SITE_SESSION_DAYS);
        tx.save(&store::SessionRecord { token_hash: session_hash.clone(), human_id: found.human_id, expires_at })?;
        Ok(Checked::Signed(expires_at, found.human_id))
    }))
    .await?;
    match checked {
        Checked::Signed(expires_at, human) => {
            // 13:7:6e: the code proved the mailbox it was sent to.
            after_sign_in(&s, human, Some(hash.as_str())).await;
            Ok(Json(SiteSession { session_token, expires_at, signup: None }))
        }
        Checked::Signup => Ok(Json(SiteSession { session_token: String::new(), expires_at: signup.expires_at, signup: Some(signup_token) })),
        Checked::Wrong => Err(wrong()),
    }
}

/// The sign-in email (13:7:3h, 13:7:5d, 13:7:6a).
pub fn email(origin: &str, token: &str, code: &str) -> Email {
    let origin = origin.trim_end_matches('/');
    Email {
        subject: subject(code),
        greeting: "Hi,".into(),
        heading: "Sign in to your account".into(),
        before: vec![
            code_line(code),
            format!(
                "Or use the button to open your sudo.date account page. It works once, within {LOGIN_LINK_MINUTES} minutes, and keeps you signed in on that browser for 30 days."
            ),
        ],
        button: Some(("Sign in".into(), format!("{origin}/account#login={token}"))),
        after: vec!["If you didn't ask for this, you can ignore this email; nobody can sign in without the link or the code.".into()],
    }
}

/// The sign-in email that returns to the consent page (13:13:4b, 13:7:6a).
pub fn consent_email(origin: &str, token: &str, code: &str, back: &ConsentReturn) -> Email {
    let origin = origin.trim_end_matches('/');
    Email {
        subject: subject(code),
        greeting: "Hi,".into(),
        heading: "Sign in to connect your app".into(),
        before: vec![
            code_line(code),
            format!(
                "Or use the button to finish connecting {} to your sudo.date agent. It works once, within {LOGIN_LINK_MINUTES} minutes, and brings you back to the question so you can approve or deny, but only in the browser it opens in.",
                back.app
            ),
        ],
        button: Some((
            "Sign in and continue".into(),
            format!("{origin}/oauth/consent#request={}&login={token}", back.request),
        )),
        after: vec!["If you didn't ask for this, you can ignore this email; nothing is connected without your approval.".into()],
    }
}

/// The sign-up email (13:7:12c, 13:6:3f): no account yet, and the code and the button that lead into creating one;
/// an invite is optional and only credits whoever shared it.
pub fn signup_email(origin: &str, token: &str, code: &str) -> Email {
    let origin = origin.trim_end_matches('/');
    Email {
        subject: signup_subject(code),
        greeting: "Hi,".into(),
        heading: "No account for this address yet".into(),
        before: vec![
            "Someone asked to sign in to sudo.date with this email address, but there is no sudo.date account for it yet.".into(),
            format!(
                "Type the code {code} on the sudo.date page where you asked, or use the button below, to create your account. No invite code is needed; if a friend invited you, their code is filled in for you. The code and the button work within {LOGIN_LINK_MINUTES} minutes."
            ),
        ],
        button: Some(("Create your account".into(), format!("{origin}/account#signup={token}"))),
        after: vec!["If you didn't ask for this, you can ignore this email; nothing was created.".into()],
    }
}

/// The email to an address with no account (13:7:3m, 13:6:3f): how a new person gets in, with no code needed.
pub fn no_account_email(origin: &str, back: Option<&ConsentReturn>) -> Email {
    let origin = origin.trim_end_matches('/');
    let connecting = match back {
        Some(b) => format!(
            "You asked from the page that connects {} to sudo.date. Go back to that page and, under \"New to sudo.date?\", press Approve; that creates your account and connects {} with no email and no invite code needed. You can also create it there with Google or Facebook.",
            b.app, b.app
        ),
        None => "If you were connecting an agent or app, go back to its sudo.date approval page and, under \"New to sudo.date?\", press Approve; that creates your account with no email and no invite code needed. You can also create it there with Google or Facebook.".into(),
    };
    Email {
        subject: NO_ACCOUNT_SUBJECT.into(),
        greeting: "Hi,".into(),
        heading: "No account for this address yet".into(),
        before: vec![
            "Someone asked to sign in to sudo.date with this email address, but there is no sudo.date account for it, so there is no sign-in link or code.".into(),
            connecting,
            format!("Or start at {origin}: give your AI agent the sign-up prompt there and it signs you up."),
        ],
        button: None,
        after: vec!["If you didn't ask for this, you can ignore this email; nothing was created.".into()],
    }
}

/// What a backfill found (13:7:3n).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Backfilled {
    /// Contact cards read.
    pub cards: usize,
    /// Exact entries written, or that a dry run would write.
    pub written: usize,
    /// Cards whose exact entry already existed.
    pub present: usize,
    /// Cards with no address (or one that could not be read).
    pub without_address: usize,
}

/// Each server once at start (marker `meta/login_emails_v2`): the backfill of 13:7:3n.
pub async fn backfill_once(s: &AppState) -> Result<Backfilled> {
    if s.store.load::<store::MarkerMeta>(BACKFILLED).await?.is_some() {
        return Ok(Backfilled::default());
    }
    let done = backfill(s, false).await?;
    s.store.save(&store::MarkerMeta::now(BACKFILLED)).await?;
    Ok(done)
}

/// 13:7:3n: writes the exact `login_emails` entry of every contact card's address that has none, naming the human
/// the legacy entry names when that human's card has exactly this address, else the card's own human. It never
/// overwrites or removes an entry, so a second run writes nothing. `dry_run` only counts.
pub async fn backfill(s: &AppState, dry_run: bool) -> Result<Backfilled> {
    let cards: Vec<ContactCardRecord> = s.store.find(store::Query::of::<ContactCardRecord>()).await?;
    let mut out = Backfilled { cards: cards.len(), ..Backfilled::default() };
    for c in cards {
        let address = s.cipher.decrypt(c.human_id.0, &c.encrypted).ok().and_then(|card| crate::waitlist::normalise_email(&card.email));
        let Some(address) = address.filter(|a| !crate::comp::is_placeholder(a)) else {
            out.without_address += 1;
            continue;
        };
        let Some(exact) = email_hash(s, &address) else {
            out.without_address += 1;
            continue;
        };
        if s.store.load::<LoginEmailRecord>(&exact).await?.is_some() {
            out.present += 1;
            continue;
        }
        let mut owner = c.human_id;
        if let Some(legacy) = legacy_hash_with(&s.ban_key, &address)
            && let Some(l) = s.store.load::<LoginEmailRecord>(&legacy).await?
            && l.human_id != owner
            && card_address(s, l.human_id).await?.is_some_and(|(a, _)| a == address)
        {
            owner = l.human_id;
        }
        if dry_run {
            out.written += 1;
            continue;
        }
        let exact = &exact;
        let wrote = store::transact(&*s.store, txn!(tx => {
            if tx.load::<LoginEmailRecord>(exact).await?.is_some() {
                return Ok(false);
            }
            tx.save(&LoginEmailRecord { email_hash: exact.clone(), human_id: owner })?;
            Ok(true)
        }))
        .await?;
        if wrote {
            out.written += 1;
        } else {
            out.present += 1;
        }
    }
    Ok(out)
}
