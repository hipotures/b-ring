use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use bring_core::shares::{self, GatewayDiscovery, GatewaySettings};
use reqwest::Url;
use rusqlite::{Connection, OptionalExtension, params};

use crate::{Moon, MoonError, Session, store};

const APPLY_TIMEOUT: Duration = Duration::from_secs(3);

fn settings_from_address(address: &str) -> Result<(Url, Option<String>), MoonError> {
    let invalid = || MoonError::invalid("Enter an HTTPS sharing service address");
    let mut public = Url::parse(address.trim()).map_err(|_| invalid())?;
    let lan = public.fragment().map(str::to_owned);
    public.set_fragment(None);
    if public.scheme() != "https"
        || !clean_url(&public)
        || (public.path() != "/" && pangolin_token(&public).is_none())
    {
        return Err(invalid());
    }

    let private = lan
        .map(|fragment| {
            let address = fragment
                .strip_prefix("lan=")
                .ok_or_else(|| MoonError::invalid("Invalid sharing service LAN address"))?;
            Url::parse(address)
                .ok()
                .filter(|url| matches!(url.scheme(), "http" | "https") && origin(url))
                .map(|url| url.origin().ascii_serialization())
                .ok_or_else(|| MoonError::invalid("Invalid sharing service LAN address"))
        })
        .transpose()?;
    Ok((public, private))
}

fn origin(url: &Url) -> bool {
    clean_url(url) && url.path() == "/"
}

fn clean_url(url: &Url) -> bool {
    url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
}

fn pangolin_token(url: &Url) -> Option<(&str, Option<&str>)> {
    let path = url.path().strip_prefix("/s/")?;
    let valid = |s: &str| {
        !s.is_empty()
            && s.len() <= 128
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    };
    match path.split_once('.') {
        Some((id, token)) if valid(id) && valid(token) => Some((token, Some(id))),
        None if valid(path) => Some((path, None)),
        _ => None,
    }
}

/// Resolve the existing Pangolin link using the same operation as its
/// dashboard. Keep only the resource origin, never the token or session.
async fn public_gateway(url: &Url) -> Result<String, MoonError> {
    let Some((token, id)) = pangolin_token(url) else {
        return Ok(url.origin().ascii_serialization());
    };
    let mut body = serde_json::json!({ "accessToken": token });
    if let Some(id) = id {
        body["accessTokenId"] = id.into();
    }
    let api = format!(
        "{}/api/v1/auth/access-token",
        url.origin().ascii_serialization()
    );
    let response = client_for_discovery()?
        .post(api)
        .header("X-CSRF-Token", "x-csrf-protection")
        .json(&body)
        .send()
        .await?;
    let invalid = || MoonError::invalid("Pangolin did not return an HTTPS share resource");
    if !response.status().is_success() {
        return Err(invalid());
    }
    let response = read_discovery_response(response, 4096).await?;
    let value: serde_json::Value = serde_json::from_slice(&response).map_err(|_| invalid())?;
    let target = value["data"]["redirectUrl"].as_str().ok_or_else(invalid)?;
    let target = Url::parse(target).map_err(|_| invalid())?;
    if target.scheme() != "https"
        || target.host().is_none()
        || !target.username().is_empty()
        || target.password().is_some()
    {
        return Err(invalid());
    }
    Ok(target.origin().ascii_serialization())
}

/// Verify that the LAN reply comes from the same gateway as the public HTTPS
/// address. The HTTPS check happens at setup, never for Ring registrations.
async fn discover_gateway(public_url: &str) -> Result<String, MoonError> {
    let mut challenge = [0; 32];
    getrandom::fill(&mut challenge)
        .map_err(|_| MoonError::storage("Cannot create discovery request"))?;
    let challenge = bring_core::codec::hex_encode(&challenge);
    let proof_url = format!("{public_url}/s/_discover/{challenge}");
    let response = client_for_discovery()?
        .get(&proof_url)
        .send()
        .await?
        .error_for_status()?;
    let key = read_discovery_response(response, 64).await?;
    let key = std::str::from_utf8(&key)
        .ok()
        .and_then(bring_core::codec::hex_decode::<32>)
        .ok_or_else(|| MoonError::invalid("This address does not serve B-Ring Share"))?;

    let socket = tokio::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    socket.set_broadcast(true)?;
    let port = 8081;
    let broadcast = SocketAddr::from((Ipv4Addr::BROADCAST, port));
    socket.send_to(challenge.as_bytes(), broadcast).await?;
    let mut buffer = [0; 512];
    let address = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let (len, peer) = socket.recv_from(&mut buffer).await?;
            if let Ok(reply) = serde_json::from_slice::<GatewayDiscovery>(&buffer[..len])
                && peer == reply.address
                && shares::lan_address(peer.ip())
                && shares::discovery_proof(&key, peer) == reply.proof
            {
                return Ok::<_, std::io::Error>(peer);
            }
        }
    })
    .await
    .map_err(|_| MoonError::invalid("Share service was not found on the LAN"))??;
    Ok(format!("http://{address}"))
}

fn client_for_discovery() -> Result<reqwest::Client, MoonError> {
    Ok(reqwest::Client::builder()
        .use_rustls_tls()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()?)
}

async fn read_discovery_response(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, MoonError> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len() + chunk.len() > limit {
            return Err(MoonError::invalid(
                "Unexpected response from the share service",
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn settings(db: &Connection) -> rusqlite::Result<Option<GatewaySettings>> {
    db.query_row(
        "SELECT public_url, private_url FROM sharing_setup WHERE id = 1",
        [],
        |r| {
            Ok(GatewaySettings {
                public_url: r.get(0)?,
                private_url: r.get(1)?,
            })
        },
    )
    .optional()
}

/// Keep failures individual so one offline Ring cannot block the rest.
async fn apply(session: &Session, settings: &GatewaySettings) -> Result<(), MoonError> {
    session
        .send(
            session
                .put("/shares/gateway")
                .json(settings)
                .timeout(APPLY_TIMEOUT),
        )
        .await?;
    Ok(())
}

#[derive(uniffi::Record, serde::Serialize)]
pub struct SharingSetup {
    pub address: String,
    pub applied: u32,
    pub total: u32,
}

impl Moon {
    pub(crate) async fn apply_sharing_setup(&self, session: &Session) -> Result<(), MoonError> {
        let _apply = self.sharing_apply.lock().await;
        let desired = {
            let db = self.db();
            let applied: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM sharing_setup_applied WHERE ring_id = ?1)",
                [session.ring.id],
                |r| r.get(0),
            )?;
            if applied { None } else { settings(&db)? }
        };
        let Some(desired) = desired else {
            return Ok(());
        };
        apply(session, &desired).await?;
        self.mark_sharing_setup_applied(session.ring.id, &desired)?;
        Ok(())
    }

    fn mark_sharing_setup_applied(
        &self,
        ring_id: i64,
        desired: &GatewaySettings,
    ) -> Result<(), MoonError> {
        self.db().execute(
            "INSERT OR IGNORE INTO sharing_setup_applied(ring_id)
             SELECT id FROM rings WHERE id = ?1 AND EXISTS (
                 SELECT 1 FROM sharing_setup WHERE id = 1 AND public_url = ?2 AND private_url = ?3
             )",
            params![ring_id, desired.public_url, desired.private_url],
        )?;
        Ok(())
    }

    pub(crate) fn apply_sharing_setup_for(&self, id: &str) {
        if let Ok(session) = self.session_for(id) {
            let _ = self.rt.block_on(self.apply_sharing_setup(&session));
        }
    }
}

#[uniffi::export]
impl Moon {
    pub fn sharing_setup(&self) -> Result<SharingSetup, MoonError> {
        let db = self.db();
        let address = settings(&db)?.map_or_else(String::new, |current| current.public_url);
        let applied = db.query_row("SELECT count(*) FROM sharing_setup_applied", [], |r| {
            r.get(0)
        })?;
        let total = db.query_row("SELECT count(*) FROM rings", [], |r| r.get(0))?;
        Ok(SharingSetup {
            address,
            applied,
            total,
        })
    }

    /// Save once, then use each Ring's existing paired session. Offline Rings
    /// remain pending and receive the same setting through normal sync.
    pub fn set_sharing_setup(&self, address: String) -> Result<SharingSetup, MoonError> {
        let (address, private_url) = settings_from_address(&address)?;
        let public_url = self.rt.block_on(public_gateway(&address))?;
        let private_url = match private_url {
            Some(url) => url,
            None => self.rt.block_on(discover_gateway(&public_url))?,
        };
        let desired = GatewaySettings {
            public_url,
            private_url,
        };
        let ids = {
            let mut db = self.db();
            let tx = db.transaction()?;
            if settings(&tx)?.as_ref() != Some(&desired) {
                tx.execute(
                    "INSERT INTO sharing_setup (id, public_url, private_url) VALUES (1, ?1, ?2)
                     ON CONFLICT(id) DO UPDATE SET public_url = excluded.public_url,
                                                   private_url = excluded.private_url",
                    params![desired.public_url, desired.private_url],
                )?;
                tx.execute("DELETE FROM sharing_setup_applied", [])?;
            }
            let ids = store::rings(&tx)?;
            tx.commit()?;
            ids
        };
        self.rt.block_on(async {
            let _apply = self.sharing_apply.lock().await;
            if settings(&self.db())?.as_ref() != Some(&desired) {
                return Ok::<(), MoonError>(());
            }
            for batch in ids.chunks(8) {
                let mut requests = tokio::task::JoinSet::new();
                for ring in batch {
                    if let Ok(session) = self.session_for(&ring.ring_id_hex()) {
                        let desired = desired.clone();
                        requests.spawn(async move {
                            (session.ring.id, apply(&session, &desired).await)
                        });
                    }
                }
                while let Some(done) = requests.join_next().await {
                    if let Ok((id, Ok(()))) = done {
                        self.mark_sharing_setup_applied(id, &desired)?;
                    }
                }
            }
            Ok(())
        })?;
        self.sharing_setup()
    }
}
