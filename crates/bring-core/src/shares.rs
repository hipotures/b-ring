//! Wire messages shared by Rings and the B-Ring Share service.

use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
pub struct Registration {
    pub sent_at: i64,
    pub revision: i64,
    pub port: u16,
    pub pin: [u8; 32],
    // Absent when probing the revision. An empty list clears the registration.
    pub shares: Option<Vec<RegisteredShare>>,
}

#[derive(Deserialize, Serialize)]
pub struct RegisteredShare {
    pub hash: String,
    pub expires_at: Option<i64>,
}

#[derive(Deserialize, Serialize)]
pub struct View {
    pub name: String,
    pub folder: bool,
    pub folders: Vec<String>,
    pub files: Vec<SharedFile>,
    pub has_more: bool,
}

#[derive(Deserialize, Serialize)]
pub struct SharedFile {
    pub id: i64,
    pub name: String,
    pub mime: Option<String>,
    pub size: u64,
    pub thumbnail: bool,
}

pub fn hash_token(token: &str) -> String {
    blake3::hash(token.as_bytes()).to_hex().to_string()
}

pub fn valid_token(token: &str) -> bool {
    token.len() == 64
        && token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn registration_mac(key: &str, body: &[u8]) -> blake3::Hash {
    let key = blake3::derive_key("B-Ring Share registration v1", key.as_bytes());
    blake3::keyed_hash(&key, body)
}

pub fn ring_registration_key(deployment_key: &str, pin: &[u8; 32]) -> String {
    let key = blake3::derive_key("B-Ring Share per-Ring key v1", deployment_key.as_bytes());
    blake3::keyed_hash(&key, pin).to_hex().to_string()
}
