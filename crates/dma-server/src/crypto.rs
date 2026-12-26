// Implements 13:7:12a, 2:1:1a, 2:1:2b, 2:3:2a, 11:1:1a, 13:6:2d, 13:6:2e
use crate::{ApiError, Result};
use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use rand::RngCore;
use sha2::{Digest, Sha256};

pub fn random_token(prefix: &str) -> String {
    let mut b = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut b);
    format!("{prefix}{}", hex::encode(b))
}
pub fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}
#[derive(Clone)]
pub struct ContactCardCipher {
    key: [u8; 32],
}
impl ContactCardCipher {
    pub fn new(key: [u8; 32]) -> Self {
        Self { key }
    }
    // Per-card random DEK wrapped by a configured KEK. Prefix nonce remains compatible with relational nonce split.
    pub fn encrypt(
        &self,
        human: uuid::Uuid,
        card: &dma_proto::HumanContactCard,
    ) -> Result<Vec<u8>> {
        let plaintext = serde_json::to_vec(card)?;
        self.seal(human, CARD, &plaintext)
    }
    pub fn decrypt(&self, human: uuid::Uuid, data: &[u8]) -> Result<dma_proto::HumanContactCard> {
        let mut plaintext = self.open(human, CARD, data)?;
        let result = serde_json::from_slice(&plaintext).map_err(ApiError::from);
        plaintext.fill(0);
        result
    }
    /// Implements 13:6:2d, 13:6:2e: other private bytes of a human (the sharing preference, shared photos), in the
    /// contact card's envelope under their own associated data, so one kind can never be opened as another.
    pub fn seal(&self, human: uuid::Uuid, label: Label, plaintext: &[u8]) -> Result<Vec<u8>> {
        let mut payload_nonce = [0u8; 12];
        let mut wrap_nonce = [0u8; 12];
        let mut dek = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut payload_nonce);
        rand::rngs::OsRng.fill_bytes(&mut wrap_nonce);
        rand::rngs::OsRng.fill_bytes(&mut dek);
        let kek = Aes256Gcm::new_from_slice(&self.key).map_err(|_| ApiError::internal())?;
        let card_cipher = Aes256Gcm::new_from_slice(&dek).map_err(|_| ApiError::internal())?;
        let wrap_aad = [human.as_bytes().as_slice(), label.dek].concat();
        let card_aad = [human.as_bytes().as_slice(), label.payload].concat();
        let wrapped = kek
            .encrypt(Nonce::from_slice(&wrap_nonce), Payload { msg: &dek, aad: &wrap_aad })
            .map_err(|_| ApiError::internal())?;
        let encrypted = card_cipher
            .encrypt(Nonce::from_slice(&payload_nonce), Payload { msg: plaintext, aad: &card_aad })
            .map_err(|_| ApiError::internal())?;
        dek.fill(0);
        Ok([payload_nonce.to_vec(), vec![1], wrap_nonce.to_vec(), wrapped, encrypted].concat())
    }
    pub fn open(&self, human: uuid::Uuid, label: Label, data: &[u8]) -> Result<Vec<u8>> {
        if data.len() < 89 || data[12] != 1 {
            return Err(ApiError::internal());
        }
        let kek = Aes256Gcm::new_from_slice(&self.key).map_err(|_| ApiError::internal())?;
        let wrap_aad = [human.as_bytes().as_slice(), label.dek].concat();
        let card_aad = [human.as_bytes().as_slice(), label.payload].concat();
        let mut dek = kek
            .decrypt(Nonce::from_slice(&data[13..25]), Payload { msg: &data[25..73], aad: &wrap_aad })
            .map_err(|_| ApiError::internal())?;
        let c = Aes256Gcm::new_from_slice(&dek).map_err(|_| ApiError::internal())?;
        dek.fill(0);
        c.decrypt(Nonce::from_slice(&data[..12]), Payload { msg: &data[73..], aad: &card_aad })
            .map_err(|_| ApiError::internal())
    }
    /// Implements 13:6:2e: a hex HMAC-SHA256 of `msg` under a key derived from the card key, for signed links.
    pub fn sign(&self, msg: &str) -> String {
        use hmac::{Hmac, Mac};
        let derived = Sha256::digest([self.key.as_slice(), b"dma-link-signing-v1"].concat());
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&derived).expect("any key length");
        mac.update(msg.as_bytes());
        hex::encode(mac.finalize().into_bytes())
    }
}

/// The associated data that keeps each kind of sealed bytes apart.
#[derive(Clone, Copy)]
pub struct Label {
    dek: &'static [u8],
    payload: &'static [u8],
}
const CARD: Label = Label { dek: b"dma-contact-dek-v1", payload: b"dma-contact-card-v1" };
pub const SHARING: Label = Label { dek: b"dma-sharing-dek-v1", payload: b"dma-sharing-v1" };
pub const PHOTO: Label = Label { dek: b"dma-photo-dek-v1", payload: b"dma-photo-v1" };
/// 13:7:12a: a pending sign-up's address, bound to its record.
pub const SIGNUP: Label = Label { dek: b"dma-signup-dek-v1", payload: b"dma-signup-v1" };
/// A voice copy's sample (13:9:5c).
pub const VOICE_SAMPLE: Label = Label { dek: b"dma-voice-sample-dek-v1", payload: b"dma-voice-sample-v1" };

/// Constant-time comparison of two strings' bytes.
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn verify_stripe(secret: &str, header: &str, body: &[u8], now: i64) -> Result<()> {
    use hmac::{Hmac, Mac};
    let mut timestamp = None;
    let mut signatures = Vec::new();
    for p in header.split(',') {
        if let Some(v) = p.strip_prefix("t=") {
            timestamp = v.parse::<i64>().ok()
        }
        if let Some(v) = p.strip_prefix("v1=")
            && let Ok(v) = hex::decode(v)
        {
            signatures.push(v)
        }
    }
    let t = timestamp.ok_or_else(ApiError::unauthorized)?;
    if now.abs_diff(t) > 300 {
        return Err(ApiError::unauthorized());
    }
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(secret.as_bytes())
        .map_err(|_| ApiError::internal())?;
    mac.update(format!("{t}.").as_bytes());
    mac.update(body);
    if !signatures
        .iter()
        .any(|s| mac.clone().verify_slice(s).is_ok())
    {
        return Err(ApiError::unauthorized());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn envelope_randomizes_and_binds_human_and_every_component() {
        let c = ContactCardCipher::new([7; 32]);
        let h = uuid::Uuid::new_v4();
        let card = dma_proto::HumanContactCard {
            full_name: "Private Person".into(),
            email: "private@example.test".into(),
            phone: None,
            instagram_or_socials: None,
            intro_note: "hello".into(),
        };
        let a = c.encrypt(h, &card).unwrap();
        let b = c.encrypt(h, &card).unwrap();
        assert_ne!(a, b);
        assert_eq!(c.decrypt(h, &a).unwrap(), card);
        assert!(c.decrypt(uuid::Uuid::new_v4(), &a).is_err());
        assert!(!a.windows(7).any(|w| w == b"Private"));
        for offset in [0, 12, 13, 25, 72, 73, a.len() - 1] {
            let mut tampered = a.clone();
            tampered[offset] ^= 1;
            assert!(c.decrypt(h, &tampered).is_err(), "offset {offset}");
        }
        // 13:6:2e: other kinds use their own associated data and never open as a card or as each other.
        let photo = c.seal(h, PHOTO, b"png bytes").unwrap();
        assert_eq!(c.open(h, PHOTO, &photo).unwrap(), b"png bytes");
        assert!(c.open(h, SHARING, &photo).is_err());
        assert!(c.decrypt(h, &photo).is_err());
        assert_ne!(c.sign("a"), c.sign("b"));
        assert_ne!(c.sign("a"), ContactCardCipher::new([8; 32]).sign("a"));
    }
    #[test]
    fn stripe_rejects_forgery_stale_and_extreme_timestamps() {
        use hmac::{Hmac, Mac};
        let body = b"{}";
        let secret = "test_secret_only";
        let now = 1000;
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(b"1000.");
        mac.update(body);
        let signature = hex::encode(mac.finalize().into_bytes());
        let header = format!("t=1000,v1={signature}");
        verify_stripe(secret, &header, body, now).unwrap();
        assert!(verify_stripe(secret, &header, b"{bad}", now).is_err());
        assert!(verify_stripe(secret, &header, body, 1400).is_err());
        assert!(verify_stripe(secret, "t=-9223372036854775808,v1=00", body, i64::MAX).is_err());
        assert!(verify_stripe(secret, "v1=00", body, now).is_err());
    }
}
