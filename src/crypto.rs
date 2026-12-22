//! Note encryption.
//!
//! Every blob (a note body or an attachment) is encrypted with its own random
//! 256-bit key using AES-256-GCM. The format is:
//!
//! | offset | length | content                                    |
//! |--------|--------|--------------------------------------------|
//! | 0      | 1      | format version, `0x01`                     |
//! | 1      | 12     | nonce (IV), random                         |
//! | 13     | n + 16 | ciphertext followed by the 16-byte GCM tag |
//!
//! There is no additional authenticated data. With WebCrypto:
//!
//! ```js
//! if (blob[0] !== 1) throw new Error("unknown format");
//! const key = await crypto.subtle.importKey("raw", keyBytes, "AES-GCM", false, ["decrypt"]);
//! const plain = await crypto.subtle.decrypt(
//!   { name: "AES-GCM", iv: blob.subarray(1, 13) }, key, blob.subarray(13));
//! ```
//!
//! A key travels as 64 lowercase hex characters. A blob is addressed by the
//! SHA-256 of its whole encrypted form, as Blossom does.

use std::fmt;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// Format version in the first byte of a blob.
pub const BLOB_VERSION: u8 = 1;
/// Nonce length in bytes.
pub const NONCE_LEN: usize = 12;
/// GCM tag length in bytes.
pub const TAG_LEN: usize = 16;
/// Bytes a blob is longer than its plaintext.
pub const BLOB_OVERHEAD: usize = 1 + NONCE_LEN + TAG_LEN;
/// Key length in bytes.
pub const KEY_LEN: usize = 32;

/// Errors from encryption and decryption.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CryptoError {
    /// The blob is too short or has an unknown version byte.
    #[error("not a soapstone blob")]
    Format,
    /// Wrong key, or the data was modified.
    #[error("decryption failed")]
    Decrypt,
    /// The plaintext is too large for AES-GCM.
    #[error("encryption failed")]
    Encrypt,
    /// The system random number generator failed.
    #[error("random number generator unavailable")]
    Random,
    /// A key or hash is not 64 hex characters.
    #[error("expected 64 hex characters")]
    Hex,
}

/// Fills `buf` with random bytes from the operating system.
pub fn random_bytes(buf: &mut [u8]) -> Result<(), CryptoError> {
    getrandom::fill(buf).map_err(|_| CryptoError::Random)
}

fn parse_hex32(s: &str) -> Result<[u8; 32], CryptoError> {
    let mut out = [0u8; 32];
    hex::decode_to_slice(s, &mut out).map_err(|_| CryptoError::Hex)?;
    Ok(out)
}

/// A 256-bit AES key. Wiped on drop and never shown by `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct NoteKey(Zeroizing<[u8; KEY_LEN]>);

impl NoteKey {
    /// A new random key.
    pub fn generate() -> Result<Self, CryptoError> {
        let mut key = Zeroizing::new([0u8; KEY_LEN]);
        random_bytes(key.as_mut())?;
        Ok(Self(key))
    }

    /// Wraps raw key bytes.
    pub fn from_bytes(bytes: [u8; KEY_LEN]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    /// Parses 64 hex characters.
    pub fn from_hex(s: &str) -> Result<Self, CryptoError> {
        parse_hex32(s).map(Self::from_bytes)
    }

    /// The key as 64 lowercase hex characters.
    pub fn to_hex(&self) -> String {
        hex::encode(self.as_bytes())
    }

    /// The raw key bytes.
    pub fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.0
    }
}

impl fmt::Debug for NoteKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NoteKey(..)")
    }
}

impl Serialize for NoteKey {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for NoteKey {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = Zeroizing::new(String::deserialize(d)?);
        Self::from_hex(&s).map_err(serde::de::Error::custom)
    }
}

/// The SHA-256 of an encrypted blob.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlobHash([u8; 32]);

impl BlobHash {
    /// Hashes `data`.
    pub fn of(data: &[u8]) -> Self {
        Self(Sha256::digest(data).into())
    }

    /// Parses 64 hex characters.
    pub fn from_hex(s: &str) -> Result<Self, CryptoError> {
        parse_hex32(s).map(Self)
    }

    /// The hash as 64 lowercase hex characters.
    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }
}

impl fmt::Display for BlobHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl Serialize for BlobHash {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for BlobHash {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::from_hex(&s).map_err(serde::de::Error::custom)
    }
}

/// AES-256-GCM with a fresh random nonce; returns nonce and ciphertext.
pub(crate) fn seal(
    key: &[u8; KEY_LEN],
    plaintext: &[u8],
    aad: &[u8],
) -> Result<([u8; NONCE_LEN], Vec<u8>), CryptoError> {
    let mut nonce = [0u8; NONCE_LEN];
    random_bytes(&mut nonce)?;
    let cipher = Aes256Gcm::new(key.into());
    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| CryptoError::Encrypt)?;
    Ok((nonce, ciphertext))
}

pub(crate) fn open(
    key: &[u8; KEY_LEN],
    nonce: &[u8],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    if nonce.len() != NONCE_LEN {
        return Err(CryptoError::Format);
    }
    Aes256Gcm::new(key.into())
        .decrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| CryptoError::Decrypt)
}

/// Encrypts `plaintext` into the blob format.
pub fn encrypt(key: &NoteKey, plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let (nonce, ciphertext) = seal(key.as_bytes(), plaintext, &[])?;
    let mut blob = Vec::with_capacity(1 + NONCE_LEN + ciphertext.len());
    blob.push(BLOB_VERSION);
    blob.extend_from_slice(&nonce);
    blob.extend_from_slice(&ciphertext);
    Ok(blob)
}

/// Decrypts a blob made by [`encrypt`].
pub fn decrypt(key: &NoteKey, blob: &[u8]) -> Result<Vec<u8>, CryptoError> {
    if blob.len() < BLOB_OVERHEAD || blob[0] != BLOB_VERSION {
        return Err(CryptoError::Format);
    }
    let (nonce, ciphertext) = blob[1..].split_at(NONCE_LEN);
    open(key.as_bytes(), nonce, ciphertext, &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_overhead() {
        let key = NoteKey::generate().unwrap();
        for plain in [&b""[..], b"# hello"] {
            let blob = encrypt(&key, plain).unwrap();
            assert_eq!(blob.len(), plain.len() + BLOB_OVERHEAD);
            assert_eq!(blob[0], BLOB_VERSION);
            assert_eq!(decrypt(&key, &blob).unwrap(), plain);
        }
    }

    /// Encrypted with WebCrypto, so this checks interoperability.
    #[test]
    fn fixed_vector() {
        let key = NoteKey::from_bytes([7u8; 32]);
        let blob = hex::decode(VECTOR).unwrap();
        assert_eq!(decrypt(&key, &blob).unwrap(), b"# soapstone\n");
    }

    const VECTOR: &str =
        "016919500eec098e91e98b39f37753b417523f6e5f1de5e24c3e27595ec8efa1a2a2de72405ce86966";

    #[test]
    fn nonces_differ() {
        let key = NoteKey::generate().unwrap();
        assert_ne!(encrypt(&key, b"a").unwrap(), encrypt(&key, b"a").unwrap());
    }

    #[test]
    fn tampering_and_wrong_key_fail() {
        let key = NoteKey::generate().unwrap();
        let blob = encrypt(&key, b"secret").unwrap();
        for i in 0..blob.len() {
            let mut bad = blob.clone();
            bad[i] ^= 1;
            assert!(decrypt(&key, &bad).is_err(), "byte {i}");
        }
        let other = NoteKey::generate().unwrap();
        assert_eq!(decrypt(&other, &blob), Err(CryptoError::Decrypt));
        assert_eq!(
            decrypt(&key, &blob[..BLOB_OVERHEAD - 1]),
            Err(CryptoError::Format)
        );
        assert_eq!(decrypt(&key, b""), Err(CryptoError::Format));
    }

    #[test]
    fn hex_forms() {
        let key = NoteKey::generate().unwrap();
        assert_eq!(NoteKey::from_hex(&key.to_hex()).unwrap(), key);
        assert_eq!(format!("{key:?}"), "NoteKey(..)");
        assert!(NoteKey::from_hex("abcd").is_err());
        assert!(BlobHash::from_hex(&"g".repeat(64)).is_err());
        assert_eq!(
            BlobHash::of(b"abc").to_hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
