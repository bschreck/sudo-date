// Its intro-sharing routes are retired by 10:2:2a (answer 410); kept until the direct messages work replaces them.
#![allow(dead_code)]
// Implements 13:2:6d, 13:2:1e, 13:6:2d, 13:6:2e, 13:3:1g, 13:6:2f, 13:6:2g, 13:7:3k — what a human shares after a mutual introduction:
// the preference (sealed with the contact-card key), shared photos (safety-checked, sealed, seen only through signed
// links), and what a released introduction shows of each side.
use crate::store::{OnboardingRecord, Query, SharedPhotoRecord, SharingRecord, StoreExt, TxExt};
use crate::*;
use axum::extract::FromRequestParts;
use base64::Engine;

pub const MAX_PHOTO_BYTES: usize = 5 * 1024 * 1024;
pub const MAX_PHOTOS: usize = 6;
pub const LINK_DAYS: i64 = 7;
const MAX_HANDLE: usize = 100;
const MAX_LINK: usize = 200;
const MAX_LINKS: usize = 5;
/// Said whenever something is shared (13:6:2g).
pub const STAYS_WITH_THEM: &str = "Anything shared stays with the person it was shared with: removing it here stops showing it, but cannot take back a copy they kept.";

/// Who is sharing: an active agent's key, or the onboarding key before activation (13:2:1e).
pub struct SharerAuth {
    pub human: HumanId,
    pub agent: Option<AgentId>,
}
impl FromRequestParts<AppState> for SharerAuth {
    type Rejection = ApiError;
    async fn from_request_parts(p: &mut Parts, s: &AppState) -> Result<Self> {
        let t = bearer(&p.headers).ok_or_else(ApiError::unauthorized)?;
        let hash = crate::auth::credential_hash(s, t).await?;
        if let Some((a, h)) = db::active_key_owner(s, &hash).await? {
            return Ok(Self { human: h, agent: Some(a) });
        }
        let o = s
            .store
            .find::<OnboardingRecord>(Query::of::<OnboardingRecord>().eq("provisional_key_hash", hash.clone()))
            .await?
            .into_iter()
            .find(|o| o.expires > Utc::now());
        match o {
            Some(o) => Ok(Self { human: o.human, agent: None }),
            // 13:2:6d: a lapsed draft's key says so.
            None => Err(crate::onboarding::not_active(&*s.store, &hash, crate::oauth::is_access_token(t)).await),
        }
    }
}

pub fn seal(cipher: &ContactCardCipher, h: HumanId, p: &SharingPreference) -> Result<SharingRecord> {
    let bytes = serde_json::to_vec(p)?;
    Ok(SharingRecord { human_id: h, encrypted: cipher.seal(h.0, security::SHARING, &bytes)?, updated_at: Utc::now() })
}
fn unseal(cipher: &ContactCardCipher, r: &SharingRecord) -> Result<SharingPreference> {
    let bytes = cipher.open(r.human_id.0, security::SHARING, &r.encrypted)?;
    serde_json::from_slice(&bytes).map_err(|_| ApiError::internal())
}
pub async fn tx_preference(tx: &mut dyn store::Tx, cipher: &ContactCardCipher, h: HumanId) -> Result<Option<SharingPreference>> {
    let r: Option<SharingRecord> = tx.load(&h.to_string()).await?;
    r.map(|r| unseal(cipher, &r)).transpose()
}
/// The human's contact card: the active one, or the onboarding draft's before activation.
pub async fn tx_card(tx: &mut dyn store::Tx, cipher: &ContactCardCipher, h: HumanId) -> Result<Option<HumanContactCard>> {
    if let Some(c) = tx.load::<store::ContactCardRecord>(&h.to_string()).await? {
        return cipher.decrypt(h.0, &c.encrypted).map(Some);
    }
    let drafts: Vec<OnboardingRecord> = tx.find(Query::of::<OnboardingRecord>().eq("human_id", h.to_string())).await?;
    for o in drafts.iter().filter(|o| o.expires > Utc::now()) {
        if let Some(c) = o.full_draft(cipher)?.contact_card {
            return Ok(Some(c));
        }
    }
    Ok(None)
}
/// The human's photos, oldest first.
pub async fn tx_photos(tx: &mut dyn store::Tx, h: HumanId) -> Result<Vec<SharedPhotoRecord>> {
    let mut v: Vec<SharedPhotoRecord> =
        tx.find(Query::of::<SharedPhotoRecord>().eq("human_id", h.to_string())).await?;
    v.sort_by_key(|p| p.created_at);
    Ok(v)
}

fn clean_handle(field: &str, v: &str) -> Result<Option<String>> {
    let v = v.trim();
    if v.is_empty() {
        return Ok(None);
    }
    if v.chars().count() > MAX_HANDLE || v.chars().any(char::is_control) {
        return Err(ApiError::bad(format!("{field} must be at most {MAX_HANDLE} characters on one line")));
    }
    Ok(Some(v.to_string()))
}
fn clean_link(v: &str) -> Result<Option<String>> {
    let v = v.trim();
    if v.is_empty() {
        return Ok(None);
    }
    let ok_scheme = v.starts_with("https://") || v.starts_with("http://");
    if !ok_scheme || v.chars().count() > MAX_LINK || v.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(ApiError::bad(format!(
            "each of other_links must be an http or https link of at most {MAX_LINK} characters"
        )));
    }
    Ok(Some(v.to_string()))
}
fn clean_phone(v: &str) -> Result<Option<String>> {
    let v = v.trim();
    if v.is_empty() {
        return Ok(None);
    }
    // 13:6:2d, 13:12:1a: kept in E.164; a bare number is a US one.
    crate::phone::normalise(v).map(Some).ok_or_else(|| ApiError::bad(crate::phone::BAD_FORMAT))
}

/// Applies changes under the rules of 13:6:2d: every item but platform_messages needs a value.
pub fn apply(mut p: SharingPreference, c: &SharingChoices, card: Option<&HumanContactCard>) -> Result<SharingPreference> {
    if let Some(v) = c.photo_first {
        p.photo_first = v;
    }
    if let Some(v) = &c.instagram {
        p.instagram = clean_handle("instagram", v)?;
    }
    if let Some(v) = &c.linkedin {
        p.linkedin = clean_handle("linkedin", v)?;
    }
    if let Some(v) = &c.x {
        p.x = clean_handle("x", v)?;
    }
    if let Some(v) = &c.other_links {
        let links: Vec<String> = v.iter().map(|l| clean_link(l)).collect::<Result<Vec<_>>>()?.into_iter().flatten().collect();
        if links.len() > MAX_LINKS {
            return Err(ApiError::bad(format!("at most {MAX_LINKS} other_links")));
        }
        p.other_links = links;
    }
    if let Some(v) = &c.phone {
        p.phone = clean_phone(v)?;
    }
    if let Some(v) = &c.share {
        p.share = ShareItem::ordered(v);
    }
    for item in &p.share {
        let missing = match item {
            ShareItem::PlatformMessages => false,
            ShareItem::Instagram => p.instagram.is_none(),
            ShareItem::Linkedin => p.linkedin.is_none(),
            ShareItem::X => p.x.is_none(),
            ShareItem::OtherLinks => p.other_links.is_empty(),
            // Before the contact card exists the email is checked at activation (13:2:1a).
            ShareItem::Email => card.is_some_and(|c| !c.email.contains('@')),
            ShareItem::Phone => p.phone.is_none() && !card.is_some_and(|c| c.phone.as_deref().is_some_and(|x| !x.trim().is_empty())),
        };
        if missing {
            let key = store::tag(item);
            return Err(ApiError::bad(format!("to share {key}, give its value too ({key})")));
        }
    }
    Ok(p)
}

/// A signed link to one photo, valid `LINK_DAYS` (13:6:2e).
pub fn photo_view(s: &AppState, p: &SharedPhotoRecord) -> SharedPhotoView {
    let exp = Utc::now() + Duration::days(LINK_DAYS);
    let e = exp.timestamp();
    let sig = s.cipher.sign(&format!("shared-photo:{}:{e}", p.photo_id));
    SharedPhotoView {
        photo_id: p.photo_id.clone(),
        url: format!("{}/shared-photos/{}.{e}.{sig}", s.public_origin.trim_end_matches('/'), p.photo_id),
        link_expires_at: exp,
        added_at: p.created_at,
    }
}

pub async fn view_of(s: &AppState, h: HumanId) -> Result<SharingView> {
    let cipher = &s.cipher;
    let (pref, photos) = store::transact(&*s.store, txn!(tx => {
        Ok((tx_preference(tx, cipher, h).await?, tx_photos(tx, h).await?))
    }))
    .await?;
    let using_default = pref.is_none();
    let p = pref.unwrap_or_default();
    Ok(SharingView {
        using_default,
        photo_first: p.photo_first,
        share: p.share,
        instagram: p.instagram,
        linkedin: p.linkedin,
        x: p.x,
        other_links: p.other_links,
        phone: p.phone,
        photos: photos.iter().map(|x| photo_view(s, x)).collect(),
        max_photos: MAX_PHOTOS as u32,
        note: if using_default {
            format!("No preference saved yet, so the default applies: photos first, then only keep talking through your agents on sudo.date. The email is never shared unless your human chooses it. Ask them what they would like to share and save it with update_sharing. {STAYS_WITH_THEM}")
        } else {
            format!("After a mutual introduction the other person gets these, photos first. {STAYS_WITH_THEM}")
        },
    })
}

fn quote(q: &str) -> Result<String> {
    let q = q.trim();
    if q.chars().count() < 2 || q.chars().count() > 500 {
        return Err(ApiError::bad("human_confirmation must quote your human's own words, verbatim (2 to 500 characters)"));
    }
    Ok(q.to_string())
}
fn consent(agent: Option<AgentId>, h: HumanId, kind: &str, quoted: &str) -> store::ConsentRecord {
    store::ConsentRecord {
        id: uuid::Uuid::new_v4(),
        agent_id: agent.unwrap_or(crate::account::NO_AGENT),
        human_id: h,
        kind: kind.into(),
        quoted_text: quoted.chars().take(500).collect(),
        created_at: Utc::now(),
    }
}

async fn save_choices(s: &AppState, h: HumanId, agent: Option<AgentId>, c: &SharingChoices, quoted: &str) -> Result<()> {
    let cipher = &s.cipher;
    store::transact(&*s.store, txn!(tx => {
        let card = tx_card(tx, cipher, h).await?;
        let p = apply(tx_preference(tx, cipher, h).await?.unwrap_or_default(), c, card.as_ref())?;
        tx.save(&seal(cipher, h, &p)?)?;
        tx.create(&consent(agent, h, "sharing", quoted))?;
        Ok(())
    }))
    .await
}

/// MCP `get_sharing`.
pub(crate) async fn get_for_agent(State(s): State<AppState>, who: SharerAuth) -> Result<Json<SharingView>> {
    Ok(Json(view_of(&s, who.human).await?))
}
/// MCP `update_sharing`.
pub(crate) async fn update_for_agent(
    State(s): State<AppState>,
    who: SharerAuth,
    Json(req): Json<UpdateSharing>,
) -> Result<Json<SharingView>> {
    let q = quote(&req.human_confirmation)?;
    save_choices(&s, who.human, who.agent, &req.choices(), &q).await?;
    Ok(Json(view_of(&s, who.human).await?))
}
/// `PUT /api/v1/site/account/sharing` (13:7:3k).
pub(crate) async fn update_for_human(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
    Json(c): Json<SharingChoices>,
) -> Result<Json<AccountView>> {
    let r = crate::site::agent_record_of(&s, h).await?;
    save_choices(&s, h, Some(r.agent_id()), &c, "Changed by the human on their account page").await?;
    Ok(Json(crate::site::account_view(&s, &r).await?))
}

/// MCP `add_shared_photo`: checked, sealed and stored (13:6:2e).
pub(crate) async fn add_photo(
    State(s): State<AppState>,
    who: SharerAuth,
    Json(req): Json<AddSharedPhoto>,
) -> Result<Json<SharingView>> {
    let q = quote(&req.human_confirmation)?;
    let safety = s.image_safety.clone().ok_or_else(|| ApiError::unavailable("photo uploads are not available yet"))?;
    let h = who.human;
    let count = store::transact(&*s.store, txn!(tx => { Ok(tx_photos(tx, h).await?.len()) })).await?;
    if count >= MAX_PHOTOS {
        return Err(ApiError::bad(format!("at most {MAX_PHOTOS} photos; remove one first")));
    }
    let bytes = match (req.image_url, req.image_base64) {
        (Some(u), None) => characters::fetch_image(&u).await.map_err(ApiError::bad)?,
        (None, Some(b)) => base64::engine::general_purpose::STANDARD
            .decode(b.trim())
            .map_err(|_| ApiError::bad("image_base64 is not base64"))?,
        _ => return Err(ApiError::bad("give exactly one of image_url or image_base64")),
    };
    if bytes.len() > MAX_PHOTO_BYTES {
        return Err(ApiError::bad("the photo is over 5 MB"));
    }
    // 13:3:1g: a HEIC becomes a JPEG before the check; the 5 MB limit holds for the converted photo too.
    if !characters::accepted_upload(&bytes) {
        return Err(ApiError::bad("the photo must be JPEG, PNG, WebP or HEIC"));
    }
    let (bytes, mt) = crate::heic::normalize(bytes).await.map_err(ApiError::bad)?;
    if bytes.len() > MAX_PHOTO_BYTES {
        return Err(ApiError::bad("the photo is over 5 MB"));
    }
    let verdict = safety
        .check(&bytes, mt, characters::ImagePurpose::SharedPhoto)
        .await
        .map_err(|_| ApiError::unavailable("the photo check is unavailable right now; try again in a minute"))?;
    if !verdict.allowed {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "photo refused: {}. A shared photo can show anything real (your human, a place, a pet, a meal), \
                 but nothing sexual or violent, no public figure or famous character, and no one under 18, \
                 baby photos of your human included.",
                verdict.reason
            ),
        ));
    }
    let id = uuid::Uuid::new_v4().simple().to_string();
    let object = format!("shared-photos/{h}/{id}");
    s.videos.put(&object, &s.cipher.seal(h.0, security::PHOTO, &bytes)?).await?;
    let rec = SharedPhotoRecord {
        photo_id: id,
        human_id: h,
        object: object.clone(),
        media_type: mt.into(),
        bytes: bytes.len() as u64,
        created_at: Utc::now(),
    };
    let (rec, q, agent) = (&rec, &q, who.agent);
    let saved = store::transact(&*s.store, txn!(tx => {
        if tx_photos(tx, h).await?.len() >= MAX_PHOTOS {
            return Err(ApiError::bad(format!("at most {MAX_PHOTOS} photos; remove one first")));
        }
        tx.create(rec)?;
        tx.create(&consent(agent, h, "shared_photo", q))?;
        Ok(())
    }))
    .await;
    if let Err(e) = saved {
        let _ = s.videos.delete(&object).await;
        return Err(e);
    }
    Ok(Json(view_of(&s, h).await?))
}

async fn remove(s: &AppState, h: HumanId, id: &str) -> Result<()> {
    let id = id.to_string();
    let idr = &id;
    let object = store::transact(&*s.store, txn!(tx => {
        let p: SharedPhotoRecord = tx.load(idr).await?.filter(|p: &SharedPhotoRecord| p.human_id == h)
            .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "no such photo".into()))?;
        tx.remove::<SharedPhotoRecord>(idr);
        Ok(p.object)
    }))
    .await?;
    if s.videos.delete(&object).await.is_err() {
        crate::store::erase::delete_objects(s, vec![object]).await;
    }
    Ok(())
}
/// MCP `remove_shared_photo`.
pub(crate) async fn remove_for_agent(
    State(s): State<AppState>,
    who: SharerAuth,
    Path(id): Path<String>,
) -> Result<Json<SharingView>> {
    remove(&s, who.human, &id).await?;
    Ok(Json(view_of(&s, who.human).await?))
}
/// `POST /api/v1/site/account/shared-photos/{id}/delete` (13:7:3k).
pub(crate) async fn remove_for_human(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
    Path(id): Path<String>,
) -> Result<Json<AccountView>> {
    let r = crate::site::agent_record_of(&s, h).await?;
    remove(&s, h, &id).await?;
    Ok(Json(crate::site::account_view(&s, &r).await?))
}

/// `GET /shared-photos/{photo_id}.{expiry}.{signature}` (13:6:2e).
pub(crate) async fn serve_photo(State(s): State<AppState>, Path(token): Path<String>) -> Result<Response> {
    let mut parts = token.splitn(3, '.');
    let (Some(id), Some(e), Some(sig)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(ApiError::forbidden());
    };
    let exp: i64 = e.parse().map_err(|_| ApiError::forbidden())?;
    if exp <= Utc::now().timestamp() || !security::same(sig, &s.cipher.sign(&format!("shared-photo:{id}:{exp}"))) {
        return Err(ApiError::forbidden());
    }
    let p: SharedPhotoRecord = s.store.load(id).await?.ok_or_else(ApiError::forbidden)?;
    let sealed = s.videos.get(&p.object).await?;
    let bytes = s.cipher.open(p.human_id.0, security::PHOTO, &sealed)?;
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, p.media_type),
            (axum::http::header::CACHE_CONTROL, "private, no-store".into()),
            (axum::http::header::REFERRER_POLICY, "no-referrer".into()),
        ],
        bytes,
    )
        .into_response())
}

/// What one side shares, recorded when an introduction is released (13:6:2f).
pub async fn tx_side_share(tx: &mut dyn store::Tx, cipher: &ContactCardCipher, h: HumanId) -> Result<SideShare> {
    // 13:6:2d: no preference means the default, never the contact card or its email.
    let found = tx_preference(tx, cipher, h).await?;
    let default_choice = found.is_none();
    let p = found.unwrap_or_default();
    let photos = if p.photo_first { tx_photos(tx, h).await?.into_iter().map(|x| x.photo_id).collect() } else { vec![] };
    Ok(SideShare { default_choice, items: ShareItem::ordered(&p.share), photos })
}

/// Each shared item with its value, read now (13:6:2f).
pub fn details(items: &[ShareItem], p: Option<&SharingPreference>, card: Option<&HumanContactCard>) -> Vec<SharedDetail> {
    let mut out = Vec::new();
    let mut push = |item: ShareItem, v: Option<String>| {
        if let Some(value) = v.filter(|v| !v.trim().is_empty()) {
            out.push(SharedDetail { item, label: item.label().into(), value });
        }
    };
    for &item in &ShareItem::ordered(items) {
        match item {
            ShareItem::PlatformMessages => {}
            ShareItem::Instagram => push(item, p.and_then(|p| p.instagram.clone())),
            ShareItem::Linkedin => push(item, p.and_then(|p| p.linkedin.clone())),
            ShareItem::X => push(item, p.and_then(|p| p.x.clone())),
            ShareItem::OtherLinks => {
                for l in p.map(|p| p.other_links.clone()).unwrap_or_default() {
                    push(item, Some(l));
                }
            }
            ShareItem::Email => push(item, card.map(|c| c.email.clone())),
            ShareItem::Phone => push(item, p.and_then(|p| p.phone.clone()).or_else(|| card.and_then(|c| c.phone.clone()))),
        }
    }
    out
}

/// What the partner `h` shares on a released introduction, as their partner's agent sees it.
pub async fn tx_partner_view(
    s: &AppState,
    tx: &mut dyn store::Tx,
    h: HumanId,
    side: &SideShare,
    first_name: String,
) -> Result<PartnerShared> {
    // The card is read only for the items the side chose (email, or phone without its own number).
    let card = if side.items.iter().any(|i| matches!(i, ShareItem::Email | ShareItem::Phone)) {
        let c: Option<store::ContactCardRecord> = tx.load(&h.to_string()).await?;
        c.map(|c| s.cipher.decrypt(h.0, &c.encrypted)).transpose()?
    } else {
        None
    };
    let p = tx_preference(tx, &s.cipher, h).await?;
    let found = tx.load_many::<SharedPhotoRecord>(&side.photos).await?;
    Ok(PartnerShared {
        first_name,
        photos: found.into_iter().flatten().filter(|x| x.human_id == h).map(|x| photo_view(s, &x)).collect(),
        details: details(&side.items, p.as_ref(), card.as_ref()),
        platform_messages: side.items.contains(&ShareItem::PlatformMessages),
    })
}
