// Implements 13:16:2b, 13:16:3, 13:16:3a, 13:16:3b — what is left of the quiet-agent nudge: humans are never texted or
// emailed when their agent goes quiet (13:16:3), the old emails' unsubscribe link says so, and Twilio's opt-out
// webhooks still record STOP and START for the number.
use crate::brand;
use crate::store::{SmsOptOutRecord, StoreExt};
use crate::*;

/// The keyed-hash purpose of `sms_opt_outs` (13:16:2b, 13:12:5a).
const OPT_OUT_PURPOSE: &str = "phone-optout";

fn opt_out_hash(s: &AppState, phone: &str) -> Option<String> {
    s.ban_key.phone_hash(OPT_OUT_PURPOSE, phone)
}
/// Whether the number replied STOP or Twilio refused it as unsubscribed (13:16:2b).
pub async fn opted_out(s: &AppState, phone: &str) -> Result<bool> {
    let Some(h) = opt_out_hash(s, phone) else { return Ok(false) };
    Ok(s.store.load::<SmsOptOutRecord>(&h).await?.is_some())
}
/// Records an opt-out (13:16:2b); a number that is not one is ignored.
pub async fn record_opt_out(s: &AppState, phone: &str) -> Result<()> {
    let Some(h) = opt_out_hash(s, phone) else { return Ok(()) };
    s.store.save(&SmsOptOutRecord { phone_hash: h, created_at: Utc::now() }).await
}
/// START: the number may be texted again (13:16:2b).
pub async fn clear_opt_out(s: &AppState, phone: &str) -> Result<()> {
    let Some(h) = opt_out_hash(s, phone) else { return Ok(()) };
    s.store.remove::<SmsOptOutRecord>(&h).await
}

// ---------------------------------------------------------------- pages

fn page(status: StatusCode, title: &str, body: &str) -> Response {
    (
        status,
        [
            (axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (axum::http::header::CACHE_CONTROL, "no-store"),
            (axum::http::header::REFERRER_POLICY, "no-referrer"),
        ],
        brand::page(title, body),
    )
        .into_response()
}
// ---------------------------------------------------------------- the old unsubscribe link (13:16:3b)

/// `GET` and `POST /api/v1/nudges/unsubscribe`: these emails have stopped for everyone, so there is nothing to change.
pub(crate) async fn unsubscribe_stopped() -> Response {
    page(
        StatusCode::OK,
        "Unsubscribed",
        "<h1>These emails have stopped.</h1><p>sudo.date no longer emails anyone when their agent goes quiet on a date, so there is nothing to unsubscribe from.</p>",
    )
}

// ---------------------------------------------------------------- Twilio's webhooks (13:16:2b)

/// The URL Twilio signed: the public origin and the route's path.
fn signed_url(s: &AppState, path: &str) -> String {
    format!("{}{path}", s.public_origin.trim_end_matches('/'))
}
fn check_signature(s: &AppState, h: &HeaderMap, path: &str, form: &[(String, String)]) -> Result<()> {
    let Some(token) = s.twilio_auth_token.as_deref() else {
        return Err(ApiError::unavailable("Twilio webhooks are not configured"));
    };
    let given = h.get("x-twilio-signature").and_then(|v| v.to_str().ok()).unwrap_or_default();
    if !crate::twilio::signature_ok(token, &signed_url(s, path), form, given) {
        return Err(ApiError::forbidden());
    }
    Ok(())
}
fn field<'a>(form: &'a [(String, String)], name: &str) -> &'a str {
    form.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str()).unwrap_or_default()
}
const STATUS_PATH: &str = "/api/v1/twilio/messages/status";
const INBOUND_PATH: &str = "/api/v1/twilio/messages/inbound";

/// `POST /api/v1/twilio/messages/status`: a text refused as unsubscribed (21610) records the opt-out.
pub(crate) async fn twilio_status(
    State(s): State<AppState>,
    h: HeaderMap,
    axum::Form(form): axum::Form<Vec<(String, String)>>,
) -> Result<StatusCode> {
    check_signature(&s, &h, STATUS_PATH, &form)?;
    if field(&form, "ErrorCode") == crate::twilio::UNSUBSCRIBED.to_string() {
        record_opt_out(&s, field(&form, "To")).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/twilio/messages/inbound`: Advanced Opt-Out's `OptOutType` STOP records the opt-out and START
/// removes it; Twilio has already answered the sender, so the reply is empty TwiML.
pub(crate) async fn twilio_inbound(
    State(s): State<AppState>,
    h: HeaderMap,
    axum::Form(form): axum::Form<Vec<(String, String)>>,
) -> Result<Response> {
    check_signature(&s, &h, INBOUND_PATH, &form)?;
    let from = field(&form, "From");
    match field(&form, "OptOutType").to_ascii_uppercase().as_str() {
        "STOP" => record_opt_out(&s, from).await?,
        "START" => clear_opt_out(&s, from).await?,
        _ => {}
    }
    Ok((
        [(axum::http::header::CONTENT_TYPE, "text/xml")],
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Response></Response>",
    )
        .into_response())
}
