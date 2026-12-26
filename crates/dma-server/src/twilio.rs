// Implements 13:12:1b, 13:12:2, 13:12:2a — texting and checking sign-up and sign-in codes through Twilio Verify, and
// the line-type check through Twilio Lookup, behind one trait so development and tests use a mock.
// Implements 13:16:3b, 13:16:2b — the signature check of Twilio's Messaging webhooks (no texts are sent through
// Messaging any more).
use crate::{ApiError, Result};
use axum::http::StatusCode;

/// What a number is, as Twilio Lookup's line type intelligence says (13:12:1b).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineType {
    /// Twilio's `type`, e.g. `mobile`, `landline`, `premium`; `None` when it does not know.
    Known(String),
    Unknown,
}
impl LineType {
    /// Whether sudo.date texts this kind of number.
    pub fn textable(&self) -> bool {
        matches!(self, LineType::Known(t) if ["mobile", "personal", "fixedVoip", "nonFixedVoip"].contains(&t.as_str()))
    }
}

/// The result of checking a code (13:12:1b, 13:12:3b).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Approved,
    /// Wrong, expired, or no code was ever sent to the number.
    Rejected,
    /// Twilio's limit of wrong tries for this code was reached.
    TooManyTries,
}

/// Texts and checks codes; the number is always E.164 (13:12:1a).
#[async_trait::async_trait]
pub trait Sms: Send + Sync {
    async fn line_type(&self, phone: &str) -> Result<LineType>;
    async fn send_code(&self, phone: &str) -> Result<()>;
    async fn check_code(&self, phone: &str, code: &str) -> Result<Check>;
}

/// The answer when SMS is not configured (13:12:2a).
pub const UNAVAILABLE: &str = "sign-up by phone isn't available right now; give an email address instead";
pub fn unavailable() -> ApiError {
    ApiError::unavailable(UNAVAILABLE)
}

const VERIFY: &str = "https://verify.twilio.com/v2";
const LOOKUP: &str = "https://lookups.twilio.com/v2";
/// The friendly name of the one Verify Service (13:12:2b); also the name in the texted message. Twilio refuses a
/// name that looks like a domain, so it is not `sudo.date`.
pub const SERVICE_NAME: &str = "sudo date";

/// Twilio Verify and Lookup with a Standard API key (13:12:2a). The key never appears in errors or logs.
pub struct TwilioVerify {
    key_sid: String,
    key_secret: String,
    service_sid: String,
    client: reqwest::Client,
    verify_base: String,
    lookup_base: String,
}
impl TwilioVerify {
    pub fn new(key_sid: String, key_secret: String, service_sid: String) -> Result<Self> {
        Self::with_bases(key_sid, key_secret, service_sid, VERIFY.into(), LOOKUP.into())
    }
    /// The same client against other base URLs (tests point it at a local fake).
    pub fn with_bases(
        key_sid: String,
        key_secret: String,
        service_sid: String,
        verify_base: String,
        lookup_base: String,
    ) -> Result<Self> {
        let ok = |s: &str, p: &str| s.starts_with(p) && s.len() > 2 && s.chars().all(|c| c.is_ascii_alphanumeric());
        if !ok(&key_sid, "SK") || key_secret.trim().is_empty() || !ok(&service_sid, "VA") {
            return Err(ApiError::bad("invalid Twilio configuration"));
        }
        Ok(Self {
            key_sid,
            key_secret: key_secret.trim().to_string(),
            service_sid,
            client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .map_err(|_| ApiError::internal())?,
            verify_base,
            lookup_base,
        })
    }
    async fn post(&self, path: &str, form: &[(&str, &str)]) -> Result<(u16, serde_json::Value)> {
        let r = self
            .client
            .post(format!("{}/Services/{}/{path}", self.verify_base, self.service_sid))
            .basic_auth(&self.key_sid, Some(&self.key_secret))
            .form(form)
            .send()
            .await
            .map_err(|_| ApiError::unavailable("text messages are unavailable right now; try again soon"))?;
        let status = r.status().as_u16();
        Ok((status, r.json().await.unwrap_or(serde_json::Value::Null)))
    }
}

/// Twilio's error code in a failed answer.
fn code_of(v: &serde_json::Value) -> i64 {
    v["code"].as_i64().unwrap_or_default()
}

#[async_trait::async_trait]
impl Sms for TwilioVerify {
    async fn line_type(&self, phone: &str) -> Result<LineType> {
        let r = self
            .client
            .get(format!("{}/PhoneNumbers/{}", self.lookup_base, urlencode(phone)))
            .query(&[("Fields", "line_type_intelligence")])
            .basic_auth(&self.key_sid, Some(&self.key_secret))
            .send()
            .await
            .map_err(|_| ApiError::unavailable("text messages are unavailable right now; try again soon"))?;
        let ok = r.status().is_success();
        let v: serde_json::Value = r.json().await.unwrap_or(serde_json::Value::Null);
        if !ok {
            tracing::warn!(code = code_of(&v), "twilio lookup refused");
            return Err(ApiError::unavailable("text messages are unavailable right now; try again soon"));
        }
        if v["valid"] == false {
            return Ok(LineType::Unknown);
        }
        Ok(match v["line_type_intelligence"]["type"].as_str() {
            Some(t) if !t.is_empty() => LineType::Known(t.to_string()),
            _ => LineType::Unknown,
        })
    }
    async fn send_code(&self, phone: &str) -> Result<()> {
        let (status, v) = self.post("Verifications", &[("To", phone), ("Channel", "sms")]).await?;
        if (200..300).contains(&status) {
            return Ok(());
        }
        Err(match code_of(&v) {
            // Max send attempts reached for this number.
            60203 => ApiError(StatusCode::TOO_MANY_REQUESTS, "too many codes sent; wait a while and try again".into()),
            // Invalid number, landline, unsupported region, or blocked by Twilio's fraud guard.
            60200 | 60205 | 21211 | 21408 | 21614 | 60410 | 60605 => ApiError::bad(
                "sudo.date can't text that number; give a mobile number or an email address instead",
            ),
            c => {
                tracing::warn!(status, code = c, "twilio verify send refused");
                ApiError::unavailable("text messages are unavailable right now; try again soon")
            }
        })
    }
    async fn check_code(&self, phone: &str, code: &str) -> Result<Check> {
        let (status, v) = self.post("VerificationCheck", &[("To", phone), ("Code", code)]).await?;
        if (200..300).contains(&status) {
            return Ok(match v["status"].as_str() {
                Some("approved") => Check::Approved,
                Some("max_attempts_reached") => Check::TooManyTries,
                _ => Check::Rejected,
            });
        }
        // 404: no pending verification (expired, used, or never sent); 60202: too many wrong tries.
        match (status, code_of(&v)) {
            (_, 60202) => Ok(Check::TooManyTries),
            (404, _) | (_, 20404) => Ok(Check::Rejected),
            (_, c) => {
                tracing::warn!(status, code = c, "twilio verify check refused");
                Err(ApiError::unavailable("text messages are unavailable right now; try again soon"))
            }
        }
    }
}

// ---------------------------------------------------------------- the Messaging webhooks (13:16:2b, 13:16:3b)

/// Twilio's error for a number that has unsubscribed from the sender.
pub const UNSUBSCRIBED: i64 = 21610;

/// Twilio's request signature (13:16:2b): base64 of HMAC-SHA1, under the account's auth token, of the full URL
/// followed by each form field's name and value, sorted by name.
pub fn signature(auth_token: &str, url: &str, params: &[(String, String)]) -> String {
    use aws_lc_rs::hmac;
    use base64::Engine;
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, auth_token.as_bytes());
    let tag = hmac::sign(&key, signed_data(url, params).as_bytes());
    base64::engine::general_purpose::STANDARD.encode(tag.as_ref())
}
fn signed_data(url: &str, params: &[(String, String)]) -> String {
    let mut sorted: Vec<&(String, String)> = params.iter().collect();
    sorted.sort();
    let mut data = url.to_string();
    for (k, v) in sorted {
        data.push_str(k);
        data.push_str(v);
    }
    data
}
/// Whether `given` is Twilio's signature of this request, compared in constant time.
pub fn signature_ok(auth_token: &str, url: &str, params: &[(String, String)], given: &str) -> bool {
    use aws_lc_rs::hmac;
    use base64::Engine;
    let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(given.trim()) else { return false };
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, auth_token.as_bytes());
    hmac::verify(&key, signed_data(url, params).as_bytes(), &raw).is_ok()
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// Development and tests (13:12:2a): records each code it would text, and checks against the last one. Numbers
/// starting `+1900` are premium and `+1555000` landlines; Twilio's limit of 5 wrong tries per code applies.
#[derive(Default)]
pub struct MockSms {
    inner: std::sync::Mutex<MockInner>,
}
#[derive(Default)]
struct MockInner {
    /// (number, code) in the order sent.
    sent: Vec<(String, String)>,
    /// The pending code per number and the wrong tries against it.
    pending: std::collections::HashMap<String, (String, u32)>,
    lookups: usize,
}
impl MockSms {
    /// Every (number, code) texted so far.
    pub fn sent(&self) -> Vec<(String, String)> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).sent.clone()
    }
    /// The last code texted to `phone`.
    pub fn last_code(&self, phone: &str) -> Option<String> {
        self.sent().into_iter().rev().find(|(p, _)| p == phone).map(|(_, c)| c)
    }
    /// Lookups made so far.
    pub fn lookups(&self) -> usize {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).lookups
    }
    /// Lets the pending code of `phone` lapse, as Twilio's 10 minutes would.
    pub fn expire(&self, phone: &str) {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).pending.remove(phone);
    }
}
#[async_trait::async_trait]
impl Sms for MockSms {
    async fn line_type(&self, phone: &str) -> Result<LineType> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).lookups += 1;
        Ok(if phone.starts_with("+1900") {
            LineType::Known("premium".into())
        } else if phone.starts_with("+1555000") {
            LineType::Known("landline".into())
        } else if phone.starts_with("+999") {
            LineType::Unknown
        } else {
            LineType::Known("mobile".into())
        })
    }
    async fn send_code(&self, phone: &str) -> Result<()> {
        use rand::Rng;
        let code = format!("{:06}", rand::thread_rng().gen_range(0..1_000_000));
        let mut m = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        m.sent.push((phone.to_string(), code.clone()));
        m.pending.insert(phone.to_string(), (code, 0));
        Ok(())
    }
    async fn check_code(&self, phone: &str, code: &str) -> Result<Check> {
        let mut m = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some((expected, tries)) = m.pending.get_mut(phone) else { return Ok(Check::Rejected) };
        if *tries >= 5 {
            return Ok(Check::TooManyTries);
        }
        if expected == code {
            m.pending.remove(phone);
            return Ok(Check::Approved);
        }
        *tries += 1;
        Ok(if *tries >= 5 { Check::TooManyTries } else { Check::Rejected })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Form, Json, Router, extract::Path, routing::{get, post}};
    use std::collections::HashMap;

    #[test]
    fn only_textable_line_types_pass() {
        for t in ["mobile", "personal", "fixedVoip", "nonFixedVoip"] {
            assert!(LineType::Known(t.into()).textable(), "{t}");
        }
        for t in ["landline", "tollFree", "premium", "sharedCost", "uan", "voicemail", "pager", ""] {
            assert!(!LineType::Known(t.into()).textable(), "{t}");
        }
        assert!(!LineType::Unknown.textable());
    }

    #[test]
    fn configuration_is_checked_without_echoing_the_secret() {
        assert!(TwilioVerify::new("SKabc".into(), "s3cret".into(), "VAabc".into()).is_ok());
        for (k, s, v) in [("ACabc", "x", "VAabc"), ("SKabc", " ", "VAabc"), ("SKabc", "x", "VA/../x")] {
            let e = TwilioVerify::new(k.into(), s.into(), v.into()).err().unwrap();
            assert!(!e.1.contains("s3cret") && !e.1.contains('x'), "{}", e.1);
        }
    }

    /// The HTTP client against a local fake of Twilio's API: the paths, basic auth, form fields and the
    /// mapping of Twilio's answers and error codes.
    #[tokio::test]
    async fn the_http_client_speaks_twilios_api() {
        let expected_auth = format!("Basic {}", base64_encode("SKtest:secret"));
        let auth = expected_auth.clone();
        let check_auth = move |h: &axum::http::HeaderMap| assert_eq!(h["authorization"], auth.as_str());
        let (a1, a2, a3) = (check_auth.clone(), check_auth.clone(), check_auth);
        let app = Router::new()
            .route(
                "/v2/Services/VAtest/Verifications",
                post(move |h: axum::http::HeaderMap, Form(f): Form<HashMap<String, String>>| async move {
                    a1(&h);
                    assert_eq!(f["Channel"], "sms");
                    match f["To"].as_str() {
                        "+14155550100" => (StatusCode::CREATED, Json(serde_json::json!({"status":"pending"}))),
                        "+14155550101" => (StatusCode::TOO_MANY_REQUESTS, Json(serde_json::json!({"code":60203}))),
                        _ => (StatusCode::BAD_REQUEST, Json(serde_json::json!({"code":60200}))),
                    }
                }),
            )
            .route(
                "/v2/Services/VAtest/VerificationCheck",
                post(move |h: axum::http::HeaderMap, Form(f): Form<HashMap<String, String>>| async move {
                    a2(&h);
                    match (f["To"].as_str(), f["Code"].as_str()) {
                        ("+14155550100", "123456") => (StatusCode::OK, Json(serde_json::json!({"status":"approved"}))),
                        ("+14155550100", _) => (StatusCode::OK, Json(serde_json::json!({"status":"pending"}))),
                        ("+14155550101", _) => (StatusCode::TOO_MANY_REQUESTS, Json(serde_json::json!({"code":60202}))),
                        _ => (StatusCode::NOT_FOUND, Json(serde_json::json!({"code":20404}))),
                    }
                }),
            )
            .route(
                "/v2/PhoneNumbers/{n}",
                get(move |h: axum::http::HeaderMap, Path(n): Path<String>| async move {
                    a3(&h);
                    let t = if n == "+19005550100" { "premium" } else { "mobile" };
                    Json(serde_json::json!({"valid": true, "line_type_intelligence": {"type": t}}))
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let base = format!("http://{addr}/v2");
        let t = TwilioVerify::with_bases("SKtest".into(), "secret".into(), "VAtest".into(), base.clone(), base).unwrap();

        assert_eq!(t.line_type("+14155550100").await.unwrap(), LineType::Known("mobile".into()));
        assert_eq!(t.line_type("+19005550100").await.unwrap(), LineType::Known("premium".into()));
        t.send_code("+14155550100").await.unwrap();
        assert_eq!(t.send_code("+14155550101").await.unwrap_err().0, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(t.send_code("+14155550199").await.unwrap_err().0, StatusCode::BAD_REQUEST);
        assert_eq!(t.check_code("+14155550100", "123456").await.unwrap(), Check::Approved);
        assert_eq!(t.check_code("+14155550100", "000000").await.unwrap(), Check::Rejected);
        assert_eq!(t.check_code("+14155550101", "000000").await.unwrap(), Check::TooManyTries);
        assert_eq!(t.check_code("+14155550199", "123456").await.unwrap(), Check::Rejected);
    }

    fn base64_encode(s: &str) -> String {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(s)
    }

    /// The real Twilio, texting nobody (13:12:2d): a Lookup and a check of a code never sent, against Twilio's
    /// magic number +15005550006. Run with the key and service in the environment and `--ignored`.
    #[tokio::test]
    #[ignore]
    async fn live_twilio() {
        let env = |k: &str| std::env::var(k).expect(k);
        let t = TwilioVerify::new(env("TWILIO_API_KEY_SID"), env("TWILIO_API_KEY_SECRET"), env("DMA_TWILIO_VERIFY_SERVICE_SID"))
            .unwrap();
        let line = t.line_type("+15005550006").await.unwrap();
        println!("lookup +15005550006: {line:?} (textable: {})", line.textable());
        let check = t.check_code("+15005550006", "123456").await.unwrap();
        println!("check of a code never sent: {check:?}");
        assert_eq!(check, Check::Rejected);
    }

    /// 13:16:2b: the signature matches one computed independently (Python's hmac and hashlib over the same
    /// string), and any change to the URL, a field or the token fails it.
    #[test]
    fn webhook_signatures_follow_twilios_rule() {
        let p = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        let params = p(&[("To", "+14155550100"), ("OptOutType", "STOP"), ("From", "+14155550123"), ("Body", "STOP")]);
        let url = "https://sudo.date/api/v1/twilio/messages/inbound";
        let sig = signature("token123", url, &params);
        assert_eq!(sig, "1yqMUT0bJ49ctNZIQ/uphmWPGoA=");
        assert!(signature_ok("token123", url, &params, &sig));
        assert!(!signature_ok("token124", url, &params, &sig));
        assert!(!signature_ok("token123", "https://sudo.date/x", &params, &sig));
        let mut changed = params.clone();
        changed[1].1 = "START".into();
        assert!(!signature_ok("token123", url, &changed, &sig));
        assert!(!signature_ok("token123", url, &params, "not base64!"));
    }

    #[tokio::test]
    async fn the_mock_checks_the_last_code_and_counts_wrong_tries() {
        let m = MockSms::default();
        m.send_code("+14155550100").await.unwrap();
        let code = m.last_code("+14155550100").unwrap();
        assert_eq!(code.len(), 6);
        assert_eq!(m.check_code("+14155550100", "x").await.unwrap(), Check::Rejected);
        assert_eq!(m.check_code("+14155550100", &code).await.unwrap(), Check::Approved);
        assert_eq!(m.check_code("+14155550100", &code).await.unwrap(), Check::Rejected, "used once");
        m.send_code("+14155550100").await.unwrap();
        for _ in 0..4 {
            assert_eq!(m.check_code("+14155550100", "bad").await.unwrap(), Check::Rejected);
        }
        assert_eq!(m.check_code("+14155550100", "bad").await.unwrap(), Check::TooManyTries);
        let code = m.last_code("+14155550100").unwrap();
        assert_eq!(m.check_code("+14155550100", &code).await.unwrap(), Check::TooManyTries);
    }
}
