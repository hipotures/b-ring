use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::Path;
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::Duration;

use bring_core::Blake3Hash;
use bring_core::shares::{self, GatewayDiscovery};
use bring_uniffi::{Moon, PairedRing};
use bringd::{Config, Ring, devices};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};

struct Gateway(Child);

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_address() -> SocketAddr {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
}

async fn gateway(public: SocketAddr, private: SocketAddr) -> Gateway {
    let child = Gateway(
        Command::new(env!("CARGO_BIN_EXE_bring-share"))
            .env("BRING_SHARE_LISTEN", public.to_string())
            .env("BRING_SHARE_PRIVATE_LISTEN", private.to_string())
            .spawn()
            .unwrap(),
    );
    for _ in 0..100 {
        if let Ok(resp) = reqwest::get(format!("http://{public}/health/ready")).await
            && resp.status().is_success()
        {
            return child;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    panic!("guest service did not start");
}

async fn listener(
    ring: &Ring,
    address: SocketAddr,
) -> (SocketAddr, tokio::task::JoinHandle<std::io::Result<()>>) {
    let bind = tokio::net::TcpListener::bind(address).await.unwrap();
    let address = bind.local_addr().unwrap();
    let tls = axum_server::tls_rustls::RustlsConfig::from_config(ring.tls.server_config().unwrap());
    let server = axum_server::from_tcp_rustls(bind.into_std().unwrap(), tls).unwrap();
    let app = ring
        .router()
        .layer(axum::Extension(bringd::serve::LanHttps));
    let task = tokio::spawn(server.serve(app.into_make_service_with_connect_info::<SocketAddr>()));
    (address, task)
}

async fn paired(moon: &Arc<Moon>, ring: &Ring, address: SocketAddr) -> PairedRing {
    ring.pairing
        .set_advertise(SocketAddrV4::new(Ipv4Addr::LOCALHOST, address.port()));
    let (payload, _) = ring.pairing.start().unwrap();
    let code = payload.to_text();
    let moon = moon.clone();
    let pairing = ring.pairing.clone();
    tokio::task::spawn_blocking(move || {
        moon.pair_start(code, "Sharing installation".into())
            .unwrap();
        pairing.decide(&payload.pairing_id, true).unwrap();
        moon.pair_finish(5).unwrap()
    })
    .await
    .unwrap()
}

async fn local_ring(path: &Path) -> Ring {
    let root = path.join("files");
    std::fs::create_dir_all(root.join("Shared")).unwrap();
    std::fs::write(
        root.join("Shared/test.txt"),
        path.file_name().unwrap().as_encoded_bytes(),
    )
    .unwrap();
    Ring::start(&Config {
        ring_root: root,
        data_dir: path.join("data"),
        ..Config::default()
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn one_setting_applies_to_paired_rings_and_retries_an_offline_ring() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let dir = tempfile::tempdir().unwrap();
    let first = local_ring(&dir.path().join("first")).await;
    let second = local_ring(&dir.path().join("second")).await;
    let third = local_ring(&dir.path().join("third")).await;
    let (first_address, first_server) = listener(&first, free_address()).await;
    let (second_address, second_server) = listener(&second, free_address()).await;
    let (third_address, third_server) = listener(&third, free_address()).await;
    let first_poll = tokio::spawn(first.run_sharing(first_address));
    let second_poll = tokio::spawn(second.run_sharing(second_address));
    let third_poll = tokio::spawn(third.run_sharing(third_address));
    let db = dir.path().join("moon.db");
    let moon =
        tokio::task::spawn_blocking(move || Moon::open(db.to_string_lossy().into_owned()).unwrap())
            .await
            .unwrap();
    let first_pair = paired(&moon, &first, first_address).await;
    let second_pair = paired(&moon, &second, second_address).await;
    second_server.abort();
    let _ = second_server.await;

    let public = free_address();
    let private = free_address();
    let _gateway = gateway(public, private).await;
    let settings = {
        let moon = moon.clone();
        tokio::task::spawn_blocking(move || {
            moon.set_sharing_setup(format!("https://share.example.com#lan=http://{private}"))
                .unwrap()
        })
        .await
        .unwrap()
    };
    assert_eq!(settings.address, "https://share.example.com");
    assert_eq!((settings.applied, settings.total), (1, 2));
    let (_, second_server) = listener(&second, second_address).await;
    let settings = {
        let moon = moon.clone();
        let ring_id = second_pair.ring.ring_id.clone();
        tokio::task::spawn_blocking(move || {
            moon.sync_index_for(ring_id).unwrap();
            moon.sharing_setup().unwrap()
        })
        .await
        .unwrap()
    };
    assert_eq!((settings.applied, settings.total), (2, 2));
    let third_pair = paired(&moon, &third, third_address).await;
    assert_eq!(moon.sharing_setup().unwrap().applied, 3);

    let guest = reqwest::Client::builder().no_proxy().build().unwrap();
    for (index, (pair, address)) in [
        (first_pair, first_address),
        (second_pair, second_address),
        (third_pair, third_address),
    ]
    .into_iter()
    .enumerate()
    {
        let pin = bring_core::codec::hex_decode(&pair.ring.tls_cert_sha256).unwrap();
        let owner = bring_uniffi::share_proxy_client(pin).unwrap();
        let share: Value = owner
            .post(format!("https://{address}/api/v1/shares"))
            .bearer_auth(pair.device_token)
            .json(&json!({"path":"Shared"}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(share["online"], true);
        let url = share["url"]
            .as_str()
            .unwrap()
            .replace("https://share.example.com", &format!("http://{public}"));
        let page = guest
            .get(url)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(page.contains("test.txt"), "share from Ring {index}");
    }

    let challenge = "a".repeat(64);
    let proof = guest
        .get(format!("http://{public}/s/_discover/{challenge}"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .text()
        .await
        .unwrap();
    let key = bring_core::codec::hex_decode(&proof).unwrap();
    let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    socket.send_to(challenge.as_bytes(), private).await.unwrap();
    let mut buffer = [0; 512];
    let (len, peer) = tokio::time::timeout(Duration::from_secs(2), socket.recv_from(&mut buffer))
        .await
        .unwrap()
        .unwrap();
    let reply: GatewayDiscovery = serde_json::from_slice(&buffer[..len]).unwrap();
    assert_eq!(reply.address, peer);
    assert_eq!(reply.proof, shares::discovery_proof(&key, peer));

    for task in [first_server, second_server, third_server] {
        task.abort();
    }
    for task in [first_poll, second_poll, third_poll] {
        task.abort();
    }
    tokio::task::spawn_blocking(move || drop(moon))
        .await
        .unwrap();
}

#[tokio::test]
async fn share_checks_scope_and_revocation_and_streams_ranges() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("files");
    std::fs::create_dir_all(root.join("Photos/Day")).unwrap();
    std::fs::create_dir_all(root.join("Photos-other")).unwrap();
    std::fs::write(root.join("Photos/Day/one.txt"), b"one two three").unwrap();
    std::fs::write(root.join("Photos-other/secret.txt"), b"outside").unwrap();

    let ring = Ring::start(&Config {
        ring_root: root,
        data_dir: dir.path().join("data"),
        ..Config::default()
    })
    .await
    .unwrap();
    let (_, device) = devices::register(&ring.db.lock(), [7; 16], "Device", 0).unwrap();
    let pin = Blake3Hash::from_hex(&ring.tls.fingerprint_hex()).unwrap().0;
    let client = bring_uniffi::share_proxy_client(pin).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ring_address = listener.local_addr().unwrap();
    let tls = axum_server::tls_rustls::RustlsConfig::from_config(ring.tls.server_config().unwrap());
    let owner = format!("https://{ring_address}/api/v1/shares");
    let server = axum_server::from_tcp_rustls(listener.into_std().unwrap(), tls).unwrap();
    let app = ring
        .router()
        .layer(axum::Extension(bringd::serve::LanHttps));
    let task = tokio::spawn(server.serve(app.into_make_service_with_connect_info::<SocketAddr>()));
    let periodic = tokio::spawn(ring.run_sharing(ring_address));

    let public = free_address();
    let private = free_address();
    let daemon = gateway(public, private).await;
    let config = json!({
        "private_url": format!("http://{private}"),
        "public_url": "https://share.example.com",
    });
    let configure = || {
        client
            .put(format!("{owner}/gateway"))
            .bearer_auth(&device)
            .json(&config)
    };
    assert_eq!(
        configure().send().await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    let create = |body: Value| client.post(&owner).bearer_auth(&device).json(&body);
    let share: Value = create(json!({"path":"Photos"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let folder = share["url"]
        .as_str()
        .unwrap()
        .replace("https://share.example.com", &format!("http://{public}"));
    let guest = Client::builder().no_proxy().build().unwrap();
    let home = guest
        .get(&folder)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(home.contains("Day/"));
    let index = guest
        .get(format!("{folder}?dir=Day"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(index.contains("one.txt"));
    assert!(!index.contains("secret.txt"));

    // Static assets (The Mechanics + share app) and read-only JSON APIs.
    let css = guest
        .get(format!("http://{public}/s/_assets/vendor/the-mechanics/the-mechanics.css"))
        .send()
        .await
        .unwrap();
    assert_eq!(css.status(), StatusCode::OK);
    let root_view: Value = guest
        .get(format!("{folder}/api/view"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(root_view["name"], "Photos");
    assert_eq!(root_view["folder_stats"][0]["name"], "Day");
    assert_eq!(root_view["folder_stats"][0]["files"], 1);
    let day_view: Value = guest
        .get(format!("{folder}/api/view?dir=Day&sort=name&desc=false"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(day_view["files"][0]["name"], "one.txt");
    assert_eq!(day_view["files"][0]["rel_dir"], "Day");
    assert!(day_view["files"][0]["mtime"].as_i64().unwrap_or(0) > 0);
    assert_eq!(
        guest.get(format!("{folder}/api/calendar")).send().await.unwrap().status(),
        StatusCode::OK
    );
    assert_eq!(
        guest.get(format!("{folder}/api/points")).send().await.unwrap().status(),
        StatusCode::OK
    );

    let id = |path: &str| {
        ring.db
            .lock()
            .query_row("SELECT id FROM files WHERE path=?1", [path], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
    };
    let allowed = id("Photos/Day/one.txt");
    let outside = id("Photos-other/secret.txt");
    let by_id: Vec<Value> = guest
        .get(format!("{folder}/api/files/by-id?ids={allowed},{outside}"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(by_id.len(), 1);
    assert_eq!(by_id[0]["id"], allowed);
    assert_eq!(by_id[0]["rel_dir"], "Day");
    let download = format!("{folder}/file/{allowed}/download");
    let response = guest
        .get(&download)
        .header("Range", "bytes=4-6")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(response.text().await.unwrap(), "two");
    assert_eq!(
        guest
            .get(format!("{folder}/file/{outside}/download"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        guest
            .post(format!("http://{public}/register"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );

    drop(daemon);
    let _daemon = gateway(public, private).await;
    assert_eq!(
        guest.get(&folder).send().await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    // Restart the polling task to trigger its next cycle without changing Ring state.
    periodic.abort();
    let periodic = tokio::spawn(ring.run_sharing(ring_address));
    for _ in 0..50 {
        if guest.get(&download).send().await.unwrap().status() == StatusCode::OK {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        guest.get(&download).send().await.unwrap().status(),
        StatusCode::OK
    );

    let single: Value = create(json!({"path":"Photos/Day/one.txt", "file_id":allowed}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let single_url = single["url"]
        .as_str()
        .unwrap()
        .replace("https://share.example.com", &format!("http://{public}"));
    let single_page = guest
        .get(&single_url)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(single_page.contains("one.txt"));
    ring.db
        .lock()
        .execute(
            "UPDATE shares SET expires_at=1 WHERE id=?1",
            [single["id"].as_i64().unwrap()],
        )
        .unwrap();
    // The Ring rejects an expired share even when the gateway still has its route.
    assert_eq!(
        guest.get(&single_url).send().await.unwrap().status(),
        StatusCode::NOT_FOUND
    );

    assert_eq!(
        client
            .delete(format!("{owner}/{}", share["id"]))
            .bearer_auth(&device)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        guest.get(&download).send().await.unwrap().status(),
        StatusCode::NOT_FOUND
    );

    // Stats stay intact after revocation, visitors are hashed (never raw IP),
    // and purge removes both the share and its stats.
    let list_after: Value = client
        .get(&owner)
        .bearer_auth(&device)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let revoked_share = list_after["shares"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == share["id"])
        .unwrap();
    assert_eq!(revoked_share["revoked"], true);
    assert!(revoked_share["views"].as_i64().unwrap() >= 1);
    assert!(revoked_share["downloads"].as_i64().unwrap() >= 1);
    assert!(revoked_share["bytes_sent"].as_i64().unwrap() >= 3);
    assert!(revoked_share["visitors"].as_i64().unwrap() >= 1);
    let raw_stored: i64 = ring
        .db
        .lock()
        .query_row(
            "SELECT COUNT(*) FROM share_visitors WHERE visitor_hash LIKE '%127.0.0.1%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(raw_stored, 0);
    let file_stats: Vec<Value> = client
        .get(format!("{owner}/{}/stats", share["id"]))
        .bearer_auth(&device)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(file_stats.len(), 1);
    assert_eq!(file_stats[0]["name"], "one.txt");
    assert_eq!(file_stats[0]["rel_dir"], "Day");
    assert_eq!(
        client
            .delete(format!("{owner}/{}?purge=true", share["id"]))
            .bearer_auth(&device)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        client
            .get(format!("{owner}/{}/stats", share["id"]))
            .bearer_auth(&device)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    periodic.abort();
    task.abort();
}
