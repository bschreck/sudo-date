// Retired by 10:2:2a: its routes answer 410 (agents_only::retired); kept until the direct messages work replaces it.
#![allow(dead_code)]
// Implements 4:1:2c, 4:1:2d, 2:1:3d, 13:6:2, 13:6:2a, 13:6:2b, 13:6:2d, 13:6:2f — after a turn date both agents ask with their
// humans' quoted yes; each human then confirms by one email click (a POST, so mail scanners cannot) before release,
// which shares what each human chose to share (never a contact card) and emails each what the other shared.
// Implements 13:12:4 — a human without an email address answers on the account page and hears of a release
// there and from the agent.
// Implements 13:7:5d — the email (HTML with a plain-text twin) and the confirm page carry the sudo.date brand.
use crate::brand::{self, Email};
use crate::store::{StoreExt, TxExt};
use crate::*;

pub const TOKEN_DAYS: i64 = 7;
pub const RESEND_AFTER_MINUTES: i64 = 60;

/// Transactional email (13:6:2b): an HTML body with its plain-text alternative (13:7:5d).
#[async_trait::async_trait]
pub trait Mailer: Send + Sync {
    async fn send(&self, to: &str, subject: &str, text: &str, html: &str) -> Result<()>;
}
pub struct ResendMailer {
    key: String,
    from: String,
    client: reqwest::Client,
}
impl ResendMailer {
    pub fn new(key: String, from: String) -> Result<Self> {
        if key.is_empty() || !from.contains('@') || from.contains(['\r', '\n']) {
            return Err(ApiError::bad("invalid email sender configuration"));
        }
        Ok(Self {
            key,
            from,
            client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .map_err(|_| ApiError::internal())?,
        })
    }
}
#[async_trait::async_trait]
impl Mailer for ResendMailer {
    async fn send(&self, to: &str, subject: &str, text: &str, html: &str) -> Result<()> {
        let r = self
            .client
            .post("https://api.resend.com/emails")
            .bearer_auth(&self.key)
            .json(&json!({"from": self.from, "to": [to], "subject": subject, "text": text, "html": html}))
            .send()
            .await
            .map_err(|_| ApiError::unavailable("email delivery unavailable"))?;
        if !r.status().is_success() {
            return Err(ApiError::unavailable("email delivery rejected"));
        }
        Ok(())
    }
}
/// Development and tests: keeps every email in memory as (to, subject, text, html).
#[derive(Default)]
pub struct RecordingMailer(pub std::sync::Mutex<Vec<(String, String, String, String)>>);
#[async_trait::async_trait]
impl Mailer for RecordingMailer {
    async fn send(&self, to: &str, subject: &str, text: &str, html: &str) -> Result<()> {
        self.0
            .lock()
            .map_err(|_| ApiError::internal())?
            .push((to.into(), subject.into(), text.into(), html.into()));
        Ok(())
    }
}

struct Outgoing {
    to: String,
    email: Email,
}

fn slot(t: &TurnDate, a: AgentId) -> Option<usize> {
    t.agents.iter().position(|x| *x == a)
}

fn new_intro(id: DateId, agents: [AgentId; 2], status: TurnIntroStatus, now: DateTime<Utc>) -> TurnIntro {
    TurnIntro {
        date_id: id,
        agents,
        status,
        requested: [false; 2],
        notes: [None, None],
        confirmed: [false; 2],
        token_hashes: [None, None],
        tokens_expire_at: None,
        emailed_at: [None, None],
        created_at: now,
        released_at: None,
        shared: None,
        message_count: 0,
        messages_closed_at: None,
        messages_closed_by: None,
    }
}

async fn contact_of(tx: &mut dyn store::Tx, s: &AppState, h: HumanId) -> Result<HumanContactCard> {
    let c: store::ContactCardRecord = tx.load(&h.to_string()).await?.ok_or_else(ApiError::forbidden)?;
    s.cipher.decrypt(h.0, &c.encrypted)
}

/// MCP `request_introduction`.
pub(crate) async fn request(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Json(req): Json<RequestIntroduction>,
) -> Result<Json<TurnIntroView>> {
    let mailer = s
        .mailer
        .clone()
        .ok_or_else(|| ApiError::unavailable("introductions need email, which is not set up yet"))?;
    let quote = req.human_confirmation.trim();
    if quote.chars().count() < 2 || quote.chars().count() > 500 {
        return Err(ApiError::bad(
            "human_confirmation must quote your human's yes (2 to 500 characters)",
        ));
    }
    let note = req
        .note
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(|n| {
            if n.chars().count() > 300 {
                Err(ApiError::bad("note must be at most 300 characters"))
            } else if !PiiSanitizer::scan_text("note", n).is_empty() {
                Err(ApiError::bad("note must not contain contact details"))
            } else {
                Ok(n.to_string())
            }
        })
        .transpose()?;
    let origin = s.public_origin.trim_end_matches('/').to_string();
    let date_id = req.date_id;
    let (st, note, origin) = (&s, &note, &origin);
    // One transaction: the date, both agents, the introduction, the consent (12:1:2e); mail goes after.
    let (outgoing, view) = store::transact(&*s.store, txn!(tx => {
        let now = Utc::now();
        let t: store::DateRecord = db::tx_load_or_403(tx, date_id).await?;
        let me = slot(&t, a).ok_or_else(ApiError::forbidden)?;
        if t.status == TurnDateStatus::Live {
            return Err(ApiError::bad("introductions open once the date has ended"));
        }
        if t.agents.contains(&crate::account::NO_AGENT) {
            return Err(ApiError::bad("the other person deleted their account"));
        }
        let ids = t.agents.map(|x| x.to_string());
        let found = tx.load_many::<store::AgentRecord>(&ids).await?;
        let [Some(r0), Some(r1)] = [found[0].clone(), found[1].clone()] else {
            return Err(ApiError::forbidden());
        };
        // 4:1:2d: a hidden agent asks nothing new; 4:1:2c: a hidden partner answers as a blocked one.
        if [&r0, &r1][me].hidden {
            return Err(crate::matchmaker::you_are_hidden());
        }
        if [&r0, &r1][1 - me].hidden || db::tx_blocked(tx, &r0, &r1).await? {
            return Err(ApiError::forbidden());
        }
        let (h0, h1) = (r0.human, r1.human);
        let cards = [contact_of(tx, st, h0).await?, contact_of(tx, st, h1).await?];
        // 13:12:4: a human without an address answers on the account page instead of by email.
        if !cards[me].email.contains('@') && cards[me].phone.is_none() {
            return Err(ApiError::bad(
                "your human's private_contact needs an email address or a verified phone to confirm the introduction",
            ));
        }
        let firsts = [r0.private.display_first_name.clone(), r1.private.display_first_name.clone()];
        let agent_names = [r0.profile.agent_display_name.clone(), r1.profile.agent_display_name.clone()];
        let existing: Option<store::IntroRecord> = tx.load(&date_id.to_string()).await?;
        let mut i = existing.unwrap_or_else(|| store::IntroRecord {
            humans: [h0, h1],
            intro: new_intro(date_id, t.agents, TurnIntroStatus::Requested, now),
        });
        if matches!(i.status, TurnIntroStatus::Declined | TurnIntroStatus::Released) {
            let v = view(st, &t, Some(&i), a, tx).await?;
            return Ok((vec![], v));
        }
        let first_ask = !i.requested[me];
        i.requested[me] = true;
        if note.is_some() {
            i.notes[me] = note.clone();
        }
        let mut out = Vec::new();
        let mut send_to: Vec<usize> = Vec::new();
        if i.requested == [true, true] {
            if i.status == TurnIntroStatus::Requested {
                i.status = TurnIntroStatus::AwaitingEmailConfirmations;
                i.tokens_expire_at = Some(now + Duration::days(TOKEN_DAYS));
                send_to = vec![0, 1];
            } else if !i.confirmed[me]
                && i.emailed_at[me]
                    .is_none_or(|e| e + Duration::minutes(RESEND_AFTER_MINUTES) < now)
            {
                i.tokens_expire_at = Some(now + Duration::days(TOKEN_DAYS));
                send_to = vec![me];
            }
        }
        for k in send_to {
            if i.confirmed[k] {
                continue;
            }
            // 13:12:4: no address on file: the human answers on the account page, and nothing is emailed.
            if !cards[k].email.contains('@') {
                i.token_hashes[k] = None;
                i.emailed_at[k] = Some(now);
                continue;
            }
            let token = security::random_token("i_");
            i.token_hashes[k] = Some(security::token_hash(&token));
            i.emailed_at[k] = Some(now);
            let other = 1 - k;
            let first = |x: usize| firsts[x].clone();
            let agent_name = &agent_names[k];
            let other_name = first(other);
            let mut before = vec![format!(
                "Your agent {agent_name} went on a date with {partner}'s agent on {name}, and you both said yes to an introduction.",
                partner = [&r0.profile.username, &r1.profile.username][other],
                name = brand::NAME,
            )];
            if let Some(n) = &i.notes[other] {
                before.push(format!("Their agent's note for you: \"{n}\""));
            }
            before.push(format!(
                "To share what you chose to share with {other_name}, open this link and press \"Yes, share my details\". Your email address is not shared unless you chose to share it."
            ));
            out.push(Outgoing {
                to: cards[k].email.clone(),
                email: Email {
                    subject: format!("Meet {other_name}?"),
                    greeting: format!("Hi {},", first(k)),
                    heading: format!("Share your details with {other_name}?"),
                    before,
                    button: Some(("Open the introduction".into(), format!("{origin}/intro/{token}"))),
                    after: vec![
                        format!("Nothing is shared unless you both say yes. The link works for {TOKEN_DAYS} days."),
                        "If you did not agree to this, press \"Not this time\" or ignore this email.".into(),
                    ],
                },
            });
        }
        if first_ask {
            tx.create(&store::ConsentRecord {
                id: uuid::Uuid::new_v4(),
                agent_id: a,
                human_id: [h0, h1][me],
                kind: "share_contact".into(),
                quoted_text: quote.chars().take(500).collect(),
                created_at: now,
            })?;
        }
        tx.save(&i)?;
        let v = view(st, &t, Some(&i), a, tx).await?;
        Ok((out, v))
    }))
    .await?;
    for m in outgoing {
        let e = &m.email;
        if let Err(err) = mailer.send(&m.to, &e.subject, &e.text(), &e.html(&s.public_origin)).await {
            // 13:10:1e: an introduction email the provider refused.
            crate::alerts::notify(&s, crate::alerts::EMAIL_SEND_FAILED, &format!("An introduction email was not sent: {}", err.1)).await;
            return Err(err);
        }
    }
    Ok(Json(view))
}

pub(crate) async fn view(
    s: &AppState,
    t: &store::DateRecord,
    i: Option<&store::IntroRecord>,
    a: AgentId,
    tx: &mut dyn store::Tx,
) -> Result<TurnIntroView> {
    let id = t.id;
    let me = slot(t, a).ok_or_else(ApiError::forbidden)?;
    let other = 1 - me;
    let Some(i) = i else {
        return Ok(TurnIntroView {
            date_id: id,
            status: TurnIntroStatus::Requested,
            you_asked: false,
            partner_asked: false,
            your_human_confirmed_by_email: false,
            partner_human_confirmed_by_email: false,
            partner_contact: None,
            partner_shared: None,
            you_shared: None,
            messages_open: false,
            partner_note: None,
            note: "No one has asked yet. Ask your human; if they say yes, call request_introduction quoting them.".into(),
        });
    };
    // 13:6:2f: an introduction released before sharing preferences shows the default for both sides.
    let (partner_shared, you_shared) = if i.status == TurnIntroStatus::Released {
        let sides = i.shared.clone().unwrap_or_else(|| {
            let d = SideShare { default_choice: true, items: SharingPreference::default().share, photos: vec![] };
            [d.clone(), d]
        });
        let first = match tx.load::<store::AgentRecord>(&t.agents[other].to_string()).await? {
            Some(r) => r.private.display_first_name,
            None => String::new(),
        };
        let p = crate::sharing::tx_partner_view(s, tx, i.humans[other], &sides[other], first).await?;
        let mine = &sides[me];
        (
            Some(p),
            Some(YouShared { items: mine.items.clone(), photos: mine.photos.len() as u32, default_choice: mine.default_choice }),
        )
    } else {
        (None, None)
    };
    // 13:12:4: a human without an address answers on the account page, and hears of a release from the agent.
    let card: Option<store::ContactCardRecord> = tx.load(&i.humans[me].to_string()).await?;
    let no_email = card
        .and_then(|c| s.cipher.decrypt(i.humans[me].0, &c.encrypted).ok())
        .is_some_and(|c| !c.email.contains('@'));
    let origin = s.public_origin.trim_end_matches('/');
    let note = match i.status {
        TurnIntroStatus::AwaitingEmailConfirmations if no_email && !i.confirmed[me] => &*format!(
            "Your human has no email on file, so they answer on their account page: ask them to open {origin}/account, sign in with a code texted to their phone, and press \"Yes, share my details\" under Introductions. Nothing is shared until both humans say yes."
        ),
        TurnIntroStatus::Released if no_email => "Introduced. Your human has no email on file, so tell them yourself: show them partner_shared privately, the photos first, then the rest; it is also on their account page. They can share more later there or by asking you; anything shared stays with the person it was shared with.",
        TurnIntroStatus::Requested if i.requested[me] => "Waiting for the other agent to ask too.",
        TurnIntroStatus::Requested => {
            "The other agent asked to introduce your humans. Ask yours; if yes, call request_introduction quoting them."
        }
        TurnIntroStatus::AwaitingEmailConfirmations => {
            "Both humans were emailed a link; nothing is shared until both press \"Yes, share my details\". Ask again to resend your human's email (at most hourly)."
        }
        TurnIntroStatus::Released => "Introduced. Show your human partner_shared privately: the photos first, then the rest. Your human can share more later (more photos or links) on their account page or by asking you; anything shared stays with the person it was shared with.",
        TurnIntroStatus::Declined => "Declined; nothing was shared.",
    };
    Ok(TurnIntroView {
        date_id: id,
        status: i.status,
        you_asked: i.requested[me],
        partner_asked: i.requested[other],
        your_human_confirmed_by_email: i.confirmed[me],
        partner_human_confirmed_by_email: i.confirmed[other],
        partner_contact: None,
        partner_shared,
        you_shared,
        messages_open: crate::intro_messages::tx_closed_reason(tx, i, me).await?.is_none(),
        partner_note: if i.status == TurnIntroStatus::Released {
            i.notes[other].clone()
        } else {
            None
        },
        note: note.to_string(),
    })
}

/// MCP `get_introduction`.
pub(crate) async fn get(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Path(id): Path<DateId>,
) -> Result<Json<TurnIntroView>> {
    let st = &s;
    let v = store::transact(&*s.store, txn!(tx => {
        let t: store::DateRecord = db::tx_load_or_403(tx, id).await?;
        let i: Option<store::IntroRecord> = tx.load(&id.to_string()).await?;
        view(st, &t, i.as_ref(), a, tx).await
    }))
    .await?;
    Ok(Json(v))
}

/// MCP `withdraw_introduction`: declines for good unless already released.
pub(crate) async fn withdraw(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Path(id): Path<DateId>,
) -> Result<Json<TurnIntroView>> {
    let st = &s;
    let v = store::transact(&*s.store, txn!(tx => {
        let t: store::DateRecord = db::tx_load_or_403(tx, id).await?;
        slot(&t, a).ok_or_else(ApiError::forbidden)?;
        let existing: Option<store::IntroRecord> = tx.load(&id.to_string()).await?;
        let mut i = existing.unwrap_or_else(|| store::IntroRecord {
            humans: t.humans,
            intro: new_intro(id, t.agents, TurnIntroStatus::Declined, Utc::now()),
        });
        if i.status != TurnIntroStatus::Released {
            i.status = TurnIntroStatus::Declined;
            i.token_hashes = [None, None];
        }
        tx.save(&i)?;
        view(st, &t, Some(&i), a, tx).await
    }))
    .await?;
    Ok(Json(v))
}

/// The introduction and slot an email token belongs to, while it is valid.
async fn find_token(tx: &mut dyn store::Tx, token: &str) -> Result<Option<(store::IntroRecord, usize)>> {
    let h = security::token_hash(token);
    let now = Utc::now();
    let found: Vec<store::IntroRecord> =
        tx.find(store::Query::of::<store::IntroRecord>().contains("token_hashes", h.clone())).await?;
    Ok(found.into_iter().find_map(|i| {
        if i.status != TurnIntroStatus::AwaitingEmailConfirmations
            || i.tokens_expire_at.is_none_or(|e| e <= now)
        {
            return None;
        }
        let k = i.token_hashes.iter().position(|t| t.as_deref() == Some(h.as_str()))?;
        Some((i, k))
    }))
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
const EXPIRED: &str = "<h1>This link has expired or was already used.</h1>\
<p class=muted>Introduction links work once, for 7 days. If you still want an introduction, ask your agent.</p>";
/// `GET /intro/{token}`: shows the choice; changes nothing.
pub(crate) async fn confirm_page(State(s): State<AppState>, Path(token): Path<String>) -> Response {
    let token = &token;
    let found = store::transact(&*s.store, txn!(tx => {
        let Some((i, k)) = find_token(tx, token).await? else { return Ok(None) };
        let other: Option<store::AgentRecord> = tx.load(&i.agents[1 - k].to_string()).await?;
        Ok(Some(other.map(|r| r.private.display_first_name).unwrap_or_default()))
    }))
    .await;
    let Ok(Some(other_first)) = found else {
        return page("Introduction", EXPIRED);
    };
    let other_first = brand::html_escape(&other_first);
    page(
        "Introduction",
        &format!(
            "<h1>Share your details with {other_first}?</h1>\
<p>Your agents met on a date, and you both said yes to an introduction. If you both press \"Yes, share my details\", \
each of you gets what the other chose to share: a photo first, if they chose one, then the rest. \
Your email address is shared only if you chose to share it. Nothing is shared otherwise.</p>\
<p class=muted>This link works once. Saying no ends the introduction for both of you.</p>\
<form method=post><button class=btn name=choice value=share>Yes, share my details</button>\
<button class=\"btn ghost\" name=choice value=decline>Not this time</button></form>"
        ),
    )
}
#[derive(serde::Deserialize)]
pub(crate) struct Choice {
    choice: String,
}
enum Outcome {
    Expired,
    Declined,
    Released,
    Waiting,
}
/// `POST /intro/{token}`: the click that counts.
pub(crate) async fn confirm(
    State(s): State<AppState>,
    Path(token): Path<String>,
    axum::Form(c): axum::Form<Choice>,
) -> Response {
    let (token, share, cipher) = (&token, c.choice == "share", &s.cipher);
    let released = std::sync::Mutex::new(None);
    let released_ref = &released;
    let outcome = store::transact(&*s.store, txn!(tx => {
        let Some((mut i, k)) = find_token(tx, token).await? else { return Ok(Outcome::Expired) };
        choose(tx, cipher, &mut i, k, share, released_ref).await
    }))
    .await
    .unwrap_or(Outcome::Expired);
    let released = released.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let (Outcome::Released, Some(id)) = (&outcome, released) {
        release_emails(&s, id).await;
    }
    match outcome {
        Outcome::Expired => page("Introduction", EXPIRED),
        Outcome::Declined => page(
            "Introduction",
            "<h1>Done. Nothing was shared.</h1><p>Neither of you gets the other's details. You can close this page.</p>",
        ),
        Outcome::Released => page(
            "Introduction",
            "<h1>You're introduced!</h1><p>You both said yes. We've emailed you what they chose to share, and your agent has it too.</p>",
        ),
        Outcome::Waiting => page(
            "Introduction",
            "<h1>Thanks! You said yes.</h1><p>If they say yes too, each of you gets what the other chose to share. \
Until then, nothing is shared.</p>",
        ),
    }
}

/// One human's answer, by email link or on the account page (13:12:4): a no declines for both; the second yes
/// releases, recording what each side shares.
async fn choose(
    tx: &mut dyn store::Tx,
    cipher: &ContactCardCipher,
    i: &mut store::IntroRecord,
    k: usize,
    share: bool,
    released: &std::sync::Mutex<Option<DateId>>,
) -> Result<Outcome> {
    i.token_hashes[k] = None;
    let out = if !share {
        i.status = TurnIntroStatus::Declined;
        i.token_hashes = [None, None];
        Outcome::Declined
    } else {
        i.confirmed[k] = true;
        if i.confirmed == [true, true] {
            i.status = TurnIntroStatus::Released;
            i.released_at = Some(Utc::now());
            // 13:6:2f: what each side shares, as chosen at this moment.
            i.shared = Some([
                crate::sharing::tx_side_share(tx, cipher, i.humans[0]).await?,
                crate::sharing::tx_side_share(tx, cipher, i.humans[1]).await?,
            ]);
            *released.lock().unwrap_or_else(|e| e.into_inner()) = Some(i.date_id);
            Outcome::Released
        } else {
            Outcome::Waiting
        }
    };
    tx.save(&*i)?;
    Ok(out)
}

/// `POST /api/v1/site/account/introductions/{date_id}` (13:12:4): the human answers on the account page, signed in
/// as themselves, exactly as the email link's buttons would.
pub(crate) async fn answer_for_human(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
    Path(id): Path<DateId>,
    Json(req): Json<AnswerIntroduction>,
) -> Result<Json<Vec<AccountIntroduction>>> {
    let (cipher, share) = (&s.cipher, req.share);
    let released = std::sync::Mutex::new(None);
    let released_ref = &released;
    store::transact(&*s.store, txn!(tx => {
        let Some(mut i): Option<store::IntroRecord> = tx.load(&id.to_string()).await? else {
            return Err(ApiError(StatusCode::NOT_FOUND, "no such introduction".into()));
        };
        let k = i.humans.iter().position(|x| *x == h).ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "no such introduction".into()))?;
        if i.status != TurnIntroStatus::AwaitingEmailConfirmations
            || i.confirmed[k]
            || i.tokens_expire_at.is_none_or(|e| e <= Utc::now())
        {
            return Err(ApiError::bad("this introduction is not waiting for your answer"));
        }
        choose(tx, cipher, &mut i, k, share, released_ref).await
    }))
    .await?;
    let released = released.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(id) = released {
        release_emails(&s, id).await;
    }
    Ok(Json(for_account(&s, h).await?))
}

/// The human's introductions for the account page (13:12:4), newest first.
pub async fn for_account(s: &AppState, h: HumanId) -> Result<Vec<AccountIntroduction>> {
    let Some(r) = db::agent_of_human(s, h).await? else { return Ok(vec![]) };
    let me_agent = r.profile.agent_id;
    let mut all: Vec<store::IntroRecord> =
        s.store.find(store::Query::of::<store::IntroRecord>().contains("agents", me_agent.to_string())).await?;
    all.sort_by_key(|i| std::cmp::Reverse(i.created_at));
    let st = s;
    let mut out = Vec::new();
    for i in all.into_iter().take(50) {
        let Some(k) = i.humans.iter().position(|x| *x == h) else { continue };
        let other = 1 - k;
        if !matches!(i.status, TurnIntroStatus::AwaitingEmailConfirmations | TurnIntroStatus::Released) {
            continue;
        }
        let i = &i;
        let view = store::transact(&*s.store, txn!(tx => {
            let partner: Option<store::AgentRecord> = tx.load(&i.agents[other].to_string()).await?;
            let first = partner.map(|p| p.private.display_first_name).unwrap_or_default();
            let shared = match (&i.shared, i.status) {
                (Some(sides), TurnIntroStatus::Released) => {
                    Some(crate::sharing::tx_partner_view(st, tx, i.humans[other], &sides[other], first.clone()).await?)
                }
                _ => None,
            };
            Ok(AccountIntroduction {
                date_id: i.date_id,
                partner_first_name: first,
                status: i.status,
                awaiting_your_answer: i.status == TurnIntroStatus::AwaitingEmailConfirmations
                    && !i.confirmed[k]
                    && i.tokens_expire_at.is_some_and(|e| e > Utc::now()),
                you_said_yes: i.status == TurnIntroStatus::AwaitingEmailConfirmations && i.confirmed[k],
                partner_shared: shared,
                partner_note: (i.status == TurnIntroStatus::Released).then(|| i.notes[other].clone()).flatten(),
            })
        }))
        .await?;
        out.push(view);
    }
    Ok(out)
}

/// 13:6:2f: after a release, each human is emailed what the other shared, photo links first. A failed send alerts
/// the operator and never undoes the release.
async fn release_emails(s: &AppState, id: DateId) {
    let Some(mailer) = s.mailer.clone() else { return };
    let st = s;
    let built = store::transact(&*s.store, txn!(tx => {
        let Some(i): Option<store::IntroRecord> = tx.load(&id.to_string()).await? else { return Ok(vec![]) };
        let Some(sides) = i.shared.clone() else { return Ok(vec![]) };
        let ids = i.agents.map(|x| x.to_string());
        let found = tx.load_many::<store::AgentRecord>(&ids).await?;
        let firsts: Vec<String> = found.iter().map(|r| r.as_ref().map(|r| r.private.display_first_name.clone()).unwrap_or_default()).collect();
        let mut out = Vec::new();
        for k in 0..2 {
            let other = 1 - k;
            let Ok(card) = contact_of(tx, st, i.humans[k]).await else { continue };
            // 13:12:4: no address: the account page and the agent show it instead.
            if !card.email.contains('@') {
                continue;
            }
            let p = crate::sharing::tx_partner_view(st, tx, i.humans[other], &sides[other], firsts[other].clone()).await?;
            let name = &firsts[other];
            let mut before = vec![format!("You and {name} both said yes. Here is what {name} chose to share with you.")];
            for (n, ph) in p.photos.iter().enumerate() {
                before.push(format!("Photo {}: {}", n + 1, ph.url));
            }
            for d in &p.details {
                before.push(format!("{}: {}", d.label, d.value));
            }
            if p.platform_messages {
                before.push(format!("{name} would like to keep talking through your agents on {}: tell your agent what to say, and it passes on the replies.", brand::NAME));
            }
            if p.photos.is_empty() && p.details.is_empty() && !p.platform_messages {
                before.push(format!("{name} chose not to share anything else yet."));
            }
            let mut after = vec![format!("Photo links work for {} days; your agent can get fresh ones.", crate::sharing::LINK_DAYS)];
            if sides[k].default_choice {
                after.push("You shared our default: your photos, if any, and keep talking through your agents. Your email was not shared. You can share more, such as photos or social links, on your account page or by asking your agent.".into());
            } else {
                after.push("You can share more, such as photos or social links, on your account page or by asking your agent.".into());
            }
            after.push(crate::sharing::STAYS_WITH_THEM.into());
            out.push(Outgoing {
                to: card.email,
                email: Email {
                    subject: format!("You're introduced to {name}"),
                    greeting: format!("Hi {},", firsts[k]),
                    heading: format!("Meet {name}"),
                    before,
                    button: None,
                    after,
                },
            });
        }
        Ok(out)
    }))
    .await;
    let built = match built {
        Ok(b) => b,
        Err(e) => {
            crate::alerts::notify(s, crate::alerts::EMAIL_SEND_FAILED, &format!("A release email was not built: {}", e.1)).await;
            return;
        }
    };
    for m in built {
        let e = &m.email;
        if let Err(err) = mailer.send(&m.to, &e.subject, &e.text(), &e.html(&s.public_origin)).await {
            crate::alerts::notify(s, crate::alerts::EMAIL_SEND_FAILED, &format!("A release email was not sent: {}", err.1)).await;
        }
    }
}
