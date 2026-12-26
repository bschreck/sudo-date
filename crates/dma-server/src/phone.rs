// Implements 13:6:11a, 13:12:1, 13:12:1a, 13:12:1b, 13:12:1c, 13:12:1d, 13:12:3a, 13:12:3b, 13:12:5a, 13:12:5b, 13:2:4c, 13:2:6c — phone sign-up
// (a texted code proves the number before activation), the account page's text sign-in, the send limits, and the
// keyed hashes that find, limit and ban a number without keeping it readable.
use crate::site::client_addr;
use crate::store::{
    BannedIdentityRecord, ContactCardRecord, LoginPhoneRecord, OnboardingRecord, PhoneVerificationRecord, Query,
    SmsLimitRecord, StoreExt, TxExt,
};
use crate::twilio::Check;
use crate::*;

/// How long a texted code is good for (Twilio Verify's default).
pub const CODE_MINUTES: u32 = 10;
/// Sends per number per hour and per day (13:12:1c).
pub const PER_NUMBER_HOUR: usize = 3;
pub const PER_NUMBER_DAY: usize = 5;
/// Sends per human per hour and per day (13:12:1c).
pub const PER_HUMAN_HOUR: usize = 5;
pub const PER_HUMAN_DAY: usize = 10;
/// Text sign-in requests a client address may make per hour, and a number may receive (13:12:3a).
pub const LOGIN_PER_CLIENT: u32 = 5;
pub const LOGIN_PER_NUMBER: u32 = 3;
/// Code checks a client address may make per hour on the site (13:12:3b).
pub const CHECKS_PER_CLIENT: u32 = 10;
const HOUR: std::time::Duration = std::time::Duration::from_secs(3600);

/// The answer to every well-formed text sign-in request (13:12:3a).
pub const SENT: &str = "If that number has an account, we've texted a code";
pub const BAD_FORMAT: &str = "give a phone number: a US number like 415 555 2671, or any number in international form with + and its country code, like +44 20 7946 0958";
pub const BANNED_PHONE: &str = "this phone number can't be used to join sudo.date";
pub const NOT_MOBILE: &str = "sudo.date can only text a mobile number; give a mobile number or an email address instead";
pub const TOO_MANY_SENDS: &str = "too many codes sent; wait a while and try again";
pub const WRONG_CODE: &str =
    "that code is wrong or has expired; check it with your human, or send a new one with send_phone_code";
pub const TOO_MANY_TRIES: &str = "too many wrong codes; send a new one with send_phone_code";
pub const SIGN_IN_REFUSED: &str = "that code is wrong or has expired; ask for a new one";
pub const VERIFY_FIRST: &str =
    "verify your human's phone number first: send_phone_code, then verify_phone_code with the code they get";

/// Hash purposes (13:12:5a).
const LOGIN: &str = "phone-login";
const LIMIT: &str = "phone-limit";
const BAN: &str = "phone-ban";

/// A number in E.164 (13:12:1a, 13:12:1e): spaces, hyphens, dots and parentheses dropped, then `+` and 8 to 15
/// digits, the first not 0; a number without `+` is read as a US one (10 digits, or `1` and 10). `None` when it is
/// not one.
pub fn normalise(raw: &str) -> Option<String> {
    dma_proto::phone::to_e164(US, raw)
}
/// The country a number without `+` is read in (13:12:1a).
const US: &str = "1";

/// `+1•••••••••71`: only the last two digits show.
pub fn mask(e164: &str) -> String {
    let n = e164.len();
    if n < 4 {
        return "•••".into();
    }
    format!("{}{}{}", &e164[..2], "•".repeat(n - 4), &e164[n - 2..])
}

/// The lookup hash of `login_phones` and `phone_verifications`.
pub fn login_hash(s: &AppState, phone: &str) -> Option<String> {
    s.ban_key.phone_hash(LOGIN, phone)
}
fn limit_hash(s: &AppState, phone: &str) -> Option<String> {
    s.ban_key.phone_hash(LIMIT, phone)
}
/// The ban hash of a number (13:12:5b).
pub fn ban_hash(key: &moderation::BanKey, phone: &str) -> Option<String> {
    key.phone_hash(BAN, phone)
}

/// Whether a number belongs to a suspended person (13:12:5b).
pub async fn is_banned(store: &dyn Store, key: &moderation::BanKey, phone: &str) -> Result<bool> {
    let Some(h) = ban_hash(key, phone) else { return Ok(false) };
    Ok(store.load::<BannedIdentityRecord>(&h).await?.is_some())
}
pub async fn tx_is_banned(tx: &mut dyn store::Tx, key: &moderation::BanKey, phone: &str) -> Result<bool> {
    let Some(h) = ban_hash(key, phone) else { return Ok(false) };
    Ok(tx.load::<BannedIdentityRecord>(&h).await?.is_some())
}
pub fn banned() -> ApiError {
    ApiError(StatusCode::FORBIDDEN, BANNED_PHONE.into())
}

/// The text sign-in lookup of a verified number, written at activation (13:12:1d).
pub fn login_record(s: &AppState, h: HumanId, phone: &str) -> Option<LoginPhoneRecord> {
    login_hash(s, phone).map(|phone_hash| LoginPhoneRecord { phone_hash, human_id: h })
}

/// What activation needs of a card's number (13:12:1d): a banned number is refused; the number this onboarding
/// verified gets the sign-in lookup (and the verification is removed); an unverified number is refused when it is
/// the only contact (`has_email` false) and otherwise kept on the card without signing in.
pub async fn at_activation(
    s: &AppState,
    tx: &mut dyn store::Tx,
    h: HumanId,
    phone: Option<&str>,
    has_email: bool,
) -> Result<Option<LoginPhoneRecord>> {
    let Some(raw) = phone.map(str::trim).filter(|p| !p.is_empty()) else { return Ok(None) };
    let e164 = normalise(raw).ok_or_else(|| ApiError::bad(BAD_FORMAT))?;
    if tx_is_banned(tx, &s.ban_key, &e164).await? {
        return Err(banned());
    }
    let hash = login_hash(s, &e164).ok_or_else(|| ApiError::bad(BAD_FORMAT))?;
    let proof: Option<PhoneVerificationRecord> = tx.load(&h.to_string()).await?;
    if proof.as_ref().map(|p| p.phone_hash.as_str()) != Some(hash.as_str()) {
        return if has_email { Ok(None) } else { Err(ApiError::bad(VERIFY_FIRST)) };
    }
    tx.remove::<PhoneVerificationRecord>(&h.to_string());
    Ok(Some(LoginPhoneRecord { phone_hash: hash, human_id: h }))
}

/// Whether a draft's number is verified, for `get_onboarding_status` (13:12:1d).
pub async fn verified(s: &AppState, h: HumanId, phone: &str) -> Result<bool> {
    let Some(hash) = login_hash(s, phone) else { return Ok(false) };
    let proof: Option<PhoneVerificationRecord> = s.store.load(&h.to_string()).await?;
    Ok(proof.is_some_and(|p| p.phone_hash == hash && p.expires_at > Utc::now()))
}

/// Counts one send against the number and the human when both are within their limits (13:12:1c); `false`
/// (and nothing counted) when either is past one.
pub async fn take_send(s: &AppState, phone: &str, human: Option<HumanId>) -> Result<bool> {
    let n = format!("n-{}", limit_hash(s, phone).ok_or_else(|| ApiError::bad(BAD_FORMAT))?);
    let hk = human.map(|h| format!("h-{h}"));
    let (n, hk) = (&n, &hk);
    store::transact(&*s.store, txn!(tx => {
        let now = Utc::now();
        let fresh = |r: Option<SmsLimitRecord>, id: &str| {
            let mut r = r.unwrap_or(SmsLimitRecord { id: id.to_string(), human_id: None, sent: vec![] });
            r.sent.retain(|t| *t > now - Duration::days(1));
            r
        };
        let within = |r: &SmsLimitRecord, hour: usize, day: usize| {
            r.sent.iter().filter(|t| **t > now - Duration::hours(1)).count() < hour && r.sent.len() < day
        };
        let loaded: Option<SmsLimitRecord> = tx.load(n).await?;
        let mut number = fresh(loaded, n);
        let mut person = match hk {
            Some(id) => {
                let loaded: Option<SmsLimitRecord> = tx.load(id).await?;
                Some(fresh(loaded, id))
            }
            None => None,
        };
        if !within(&number, PER_NUMBER_HOUR, PER_NUMBER_DAY)
            || person.as_ref().is_some_and(|p| !within(p, PER_HUMAN_HOUR, PER_HUMAN_DAY))
        {
            return Ok(false);
        }
        number.sent.push(now);
        number.human_id = number.human_id.or(human);
        tx.save(&number)?;
        if let Some(p) = person.as_mut() {
            p.human_id = human;
            p.sent.push(now);
            tx.save(p)?;
        }
        // 13:6:11a: every text counts against the day's free-spend cap, and is never paused by it.
        let alert = crate::free_spend::tx_charge(tx, s.free_spend_cap_cents, crate::free_spend::Kind::Text, now).await?;
        crate::free_spend::spawn_send(s, alert);
        Ok(true)
    }))
    .await
}

pub(crate) fn sms(s: &AppState) -> Result<Arc<dyn twilio::Sms>> {
    s.sms.clone().ok_or_else(twilio::unavailable)
}

/// The live onboarding session of the caller's onboarding key, or a connection's (13:13:1e); an active agent's key
/// is told its profile is live (13:2:6c).
async fn onboarding_of(s: &AppState, h: &HeaderMap) -> Result<OnboardingRecord> {
    let hash = auth::credential_hash(s, auth::bearer(h).ok_or_else(ApiError::unauthorized)?).await?;
    let found = s
        .store
        .find::<OnboardingRecord>(Query::of::<OnboardingRecord>().eq("provisional_key_hash", hash.as_str()))
        .await?
        .into_iter()
        .find(|o| o.expires > Utc::now());
    match found {
        Some(o) => Ok(o),
        None => Err(crate::onboarding::no_live_draft(&*s.store, &hash).await),
    }
}

/// MCP `send_phone_code` (13:12:1b).
pub(crate) async fn send_for_onboarding(
    State(s): State<AppState>,
    h: HeaderMap,
    Json(r): Json<SendPhoneCode>,
) -> Result<Json<PhoneCodeSent>> {
    let o = onboarding_of(&s, &h).await?;
    let phone = normalise(&r.phone).ok_or_else(|| ApiError::bad(BAD_FORMAT))?;
    if is_banned(&*s.store, &s.ban_key, &phone).await? {
        return Err(banned());
    }
    let sms = sms(&s)?;
    if !take_send(&s, &phone, Some(o.human)).await? {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, TOO_MANY_SENDS.into()));
    }
    if !sms.line_type(&phone).await?.textable() {
        return Err(ApiError::bad(NOT_MOBILE));
    }
    sms.send_code(&phone).await?;
    Ok(Json(PhoneCodeSent {
        ok: true,
        phone: mask(&phone),
        message: format!(
            "We've texted a 6-digit code to {}. Ask your human for it, then call verify_phone_code with the same number and the code. It works for {CODE_MINUTES} minutes.",
            mask(&phone)
        ),
        expires_in_minutes: CODE_MINUTES,
    }))
}

/// MCP `verify_phone_code` (13:12:1b).
pub(crate) async fn verify_for_onboarding(
    State(s): State<AppState>,
    h: HeaderMap,
    Json(r): Json<VerifyPhoneCode>,
) -> Result<Json<PhoneVerified>> {
    let o = onboarding_of(&s, &h).await?;
    let phone = normalise(&r.phone).ok_or_else(|| ApiError::bad(BAD_FORMAT))?;
    let code: String = r.code.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    if !(4..=10).contains(&code.len()) || !code.chars().all(|c| c.is_ascii_digit()) {
        return Err(ApiError::bad(WRONG_CODE));
    }
    let sms = sms(&s)?;
    match sms.check_code(&phone, &code).await? {
        Check::Approved => {}
        Check::Rejected => return Err(ApiError::bad(WRONG_CODE)),
        Check::TooManyTries => return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, TOO_MANY_TRIES.into())),
    }
    let hash = login_hash(&s, &phone).ok_or_else(|| ApiError::bad(BAD_FORMAT))?;
    let (id, phone_ref, hash, cipher) = (o.id.to_string(), &phone, &hash, &s.cipher);
    let id = &id;
    let saved = store::transact(&*s.store, txn!(tx => {
        let Some(mut o): Option<OnboardingRecord> = tx.load(id).await? else { return Err(ApiError::unauthorized()) };
        let now = Utc::now();
        tx.save(&PhoneVerificationRecord {
            human_id: o.human,
            phone_hash: hash.clone(),
            verified_at: now,
            expires_at: o.expires,
        })?;
        // 13:2:4c: onto the draft's card, made now if the draft had none, so the human's own view shows it.
        let mut full = o.full_draft(cipher)?;
        let patch = dma_proto::PrivateContactPatch { phone: Some(phone_ref.clone()), ..Default::default() };
        full.contact_card = Some(patch.apply(full.contact_card.take()));
        o.set_draft(full, cipher)?;
        tx.save(&o)?;
        Ok(true)
    }))
    .await?;
    Ok(Json(PhoneVerified {
        ok: true,
        phone: phone.clone(),
        saved_on_contact_card: saved,
        message: format!(
            "Verified. {phone} is saved as phone on your human's private_contact (get_onboarding_status shows it); sudo.date can text it sign-in codes. It is never shown to anyone unless your human chooses to share it."
        ),
    }))
}

/// `POST /api/v1/site/login-phone` (13:12:3a): the same answer whether or not the number has an account; the
/// lookup and the text happen after the answer.
pub(crate) async fn login_request(
    State(s): State<AppState>,
    h: HeaderMap,
    Json(r): Json<SiteLoginPhoneRequest>,
) -> Result<Json<SiteLoginLinkSent>> {
    let sent = || Json(SiteLoginLinkSent { ok: true, message: SENT.into() });
    if !s.site.allow("login-phone", &client_addr(&h), LOGIN_PER_CLIENT, HOUR) {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "too many tries; please wait a while".into()));
    }
    if !r.website.trim().is_empty() {
        return Ok(sent());
    }
    let phone = normalise(&r.phone).ok_or_else(|| ApiError::bad(BAD_FORMAT))?;
    let hash = login_hash(&s, &phone).ok_or_else(|| ApiError::bad(BAD_FORMAT))?;
    if s.sms.is_none() {
        return Err(ApiError::unavailable("sign-in by text isn't available right now; use your email address"));
    }
    if !s.site.allow("login-phone-number", &hash, LOGIN_PER_NUMBER, HOUR) {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "too many tries; please wait a while".into()));
    }
    let state = s.clone();
    tokio::spawn(async move {
        if let Err(e) = send_if_known(&state, &phone, &hash).await {
            tracing::warn!("text sign-in code not sent: {}", e.1);
        }
    });
    Ok(sent())
}

/// The account a number signs in to: a lookup whose card still holds that number, not banned.
async fn account_of(s: &AppState, phone: &str, hash: &str) -> Result<Option<HumanId>> {
    let Some(found) = s.store.load::<LoginPhoneRecord>(hash).await? else { return Ok(None) };
    if is_banned(&*s.store, &s.ban_key, phone).await? {
        return Ok(None);
    }
    let h = found.human_id;
    let Some(card) = s.store.load::<ContactCardRecord>(&h.to_string()).await? else { return Ok(None) };
    let on_card = s.cipher.decrypt(h.0, &card.encrypted)?.phone.and_then(|p| normalise(&p));
    Ok((on_card.as_deref() == Some(phone)).then_some(h))
}

/// Texts a sign-in code when the number belongs to an account; returns whether one was sent.
pub async fn send_if_known(s: &AppState, phone: &str, hash: &str) -> Result<bool> {
    let Some(h) = account_of(s, phone, hash).await? else { return Ok(false) };
    let sms = sms(s)?;
    if !take_send(s, phone, Some(h)).await? {
        return Ok(false);
    }
    sms.send_code(phone).await?;
    Ok(true)
}

/// `POST /api/v1/site/login-phone/verify` (13:12:3b): a session for a known number with an approved code; one
/// refusal for everything else.
pub(crate) async fn login_verify(
    State(s): State<AppState>,
    h: HeaderMap,
    Json(r): Json<SiteLoginPhoneVerify>,
) -> Result<Json<SiteSession>> {
    if !s.site.allow("login-phone-check", &client_addr(&h), CHECKS_PER_CLIENT, HOUR) {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "too many tries; please wait a while".into()));
    }
    let phone = normalise(&r.phone).ok_or_else(|| ApiError::bad(BAD_FORMAT))?;
    let refused = || ApiError(StatusCode::UNAUTHORIZED, SIGN_IN_REFUSED.into());
    let code: String = r.code.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    if !(4..=10).contains(&code.len()) || !code.chars().all(|c| c.is_ascii_digit()) {
        return Err(refused());
    }
    let sms = sms(&s)?;
    let hash = login_hash(&s, &phone).ok_or_else(|| ApiError::bad(BAD_FORMAT))?;
    let Some(human) = account_of(&s, &phone, &hash).await? else { return Err(refused()) };
    if sms.check_code(&phone, &code).await? != Check::Approved {
        return Err(refused());
    }
    let session_token = security::random_token("dma_site_");
    let expires_at = Utc::now() + Duration::days(site::SITE_SESSION_DAYS);
    s.store
        .create(&store::SessionRecord { token_hash: security::token_hash(&session_token), human_id: human, expires_at })
        .await?;
    Ok(Json(SiteSession { session_token, expires_at, signup: None }))
}

/// On suspension (13:12:5b): the ban of the card's number, when it has one.
pub fn ban_record(
    key: &moderation::BanKey,
    card: &HumanContactCard,
    agent: AgentId,
    human: HumanId,
    categories: &[String],
    at: DateTime<Utc>,
) -> Option<BannedIdentityRecord> {
    let hash = ban_hash(key, card.phone.as_deref()?)?;
    Some(BannedIdentityRecord {
        email_hash: hash,
        agent_id: Some(agent),
        human_id: Some(human),
        categories: categories.to_vec(),
        banned_at: at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_e164() {
        assert_eq!(normalise(" +1 (415) 555-2671 ").as_deref(), Some("+14155552671"));
        // 13:12:1a: without +, a US number: bare 10 digits, with punctuation, or 11 digits starting with 1.
        assert_eq!(normalise("8185553749").as_deref(), Some("+18185553749"));
        assert_eq!(normalise("(818) 555-3749").as_deref(), Some("+18185553749"));
        assert_eq!(normalise("818.555.3749").as_deref(), Some("+18185553749"));
        assert_eq!(normalise("18185553749").as_deref(), Some("+18185553749"));
        assert_eq!(normalise("1 818 555 3749").as_deref(), Some("+18185553749"));
        // An explicit + is international.
        assert_eq!(normalise("+44.20.7946.0958").as_deref(), Some("+442079460958"));
        assert_eq!(normalise("+447911123456").as_deref(), Some("+447911123456"));
        // Garbage, and bare numbers that are not US ones.
        for bad in [
            "call me maybe",
            "818-555-37x9",
            "555 3749",
            "0185553749",
            "28185553749",
            "020 7946 0958",
            "441234567890",
            "+0123456789",
            "+1234567",
            "+1234567890123456",
            "+1415abc2671",
            "++14155552671",
            "",
            "+",
        ] {
            assert_eq!(normalise(bad), None, "{bad}");
        }
        assert_eq!(mask("+14155552671"), "+1••••••••71");
    }

    #[test]
    fn each_use_has_its_own_hash() {
        let k = moderation::BanKey::random();
        let a = k.phone_hash(LOGIN, "+1 415 555 2671").unwrap();
        assert_eq!(Some(a.clone()), k.phone_hash(LOGIN, "+14155552671"), "same number, same hash");
        assert_ne!(Some(a.clone()), k.phone_hash(LIMIT, "+14155552671"));
        assert_ne!(Some(a), ban_hash(&k, "+14155552671"));
        assert_eq!(k.phone_hash(LOGIN, "not a number"), None);
    }
}
