//! Wire messages shared by Rings and the B-Ring Share service.

use serde::{Deserialize, Serialize};

/// One installation-wide gateway, applied by a Moon over its existing pairing.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct GatewaySettings {
    pub public_url: String,
    pub private_url: String,
}

#[derive(Deserialize, Serialize)]
pub struct Announcement {
    pub revision: i64,
    pub port: u16,
    pub pin: [u8; 32],
    pub nonce: String,
}

#[derive(Deserialize, Serialize)]
pub struct ShareCatalog {
    pub revision: i64,
    pub shares: Vec<ShareRoute>,
}

#[derive(Deserialize, Serialize)]
pub struct ShareRoute {
    pub hash: String,
    pub proof: String,
}

#[derive(Deserialize, Serialize)]
pub struct GatewayDiscovery {
    pub address: std::net::SocketAddr,
    pub proof: String,
}

#[derive(Deserialize, Serialize)]
pub struct View {
    pub name: String,
    pub folder: bool,
    pub folders: Vec<String>,
    #[serde(default)]
    pub folder_stats: Vec<SharedFolder>,
    #[serde(default)]
    pub kinds: Vec<(String, u64)>,
    pub files: Vec<SharedFile>,
    #[serde(default)]
    pub total_files: u64,
    pub has_more: bool,
}

#[derive(Deserialize, Serialize)]
pub struct SharedFolder {
    pub name: String,
    pub files: u64,
    pub bytes: u64,
}

#[derive(Deserialize, Serialize)]
pub struct SharedFile {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub rel_dir: String,
    pub mime: Option<String>,
    pub size: u64,
    #[serde(default)]
    pub mtime: i64,
    pub thumbnail: bool,
}

pub fn hash_token(token: &str) -> String {
    blake3::hash(token.as_bytes()).to_hex().to_string()
}

pub fn route_proof(token: &str, pin: &[u8; 32]) -> String {
    let mut hash = blake3::Hasher::new_derive_key("B-Ring Share catalog ownership v1");
    hash.update(pin);
    hash.update(token.as_bytes());
    hash.finalize().to_hex().to_string()
}

pub fn discovery_proof(key: &[u8; 32], address: std::net::SocketAddr) -> String {
    blake3::keyed_hash(key, address.to_string().as_bytes())
        .to_hex()
        .to_string()
}

pub fn valid_token(token: &str) -> bool {
    token.len() == 64
        && token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// LAN-only connections must not follow public DNS answers or proxy settings.
pub fn lan_address(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(ip) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        std::net::IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(ip) => lan_address(ip.into()),
            None => ip.is_unique_local() || ip.is_loopback() || ip.is_unicast_link_local(),
        },
    }
}

/// Bind every new link to the source Ring without putting its identity in the URL.
pub fn share_token(random: &[u8; 32], pin: &[u8; 32]) -> String {
    let mut hash = blake3::Hasher::new_derive_key("B-Ring Share source binding v1");
    hash.update(pin);
    hash.update(random);
    let binding = hash.finalize();
    format!("b{}{}", crate::codec::hex_encode(random), binding.to_hex())
}

pub fn token_matches_ring(token: &str, pin: &[u8; 32]) -> bool {
    // Shares written by old Rings already have their original URLs.
    if valid_token(token) {
        return true;
    }
    let Some(random) = token.strip_prefix('b').and_then(|s| s.get(..64)) else {
        return false;
    };
    crate::codec::hex_decode::<32>(random).is_some_and(|random| share_token(&random, pin) == token)
}
