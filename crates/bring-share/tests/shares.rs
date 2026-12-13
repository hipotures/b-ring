use std::net::SocketAddr;
use std::process::{Child, Command};
use std::time::Duration;

use bring_core::Blake3Hash;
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

async fn gateway(public: SocketAddr, private: SocketAddr, key: &str) -> Gateway {
    let child = Gateway(
        Command::new(env!("CARGO_BIN_EXE_bring-share"))
            .env("BRING_SHARE_REGISTRATION_KEY", key)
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
    let task = tokio::spawn(server.serve(ring.router().into_make_service()));
    let periodic = tokio::spawn(ring.run_sharing(ring_address));

    let public = free_address();
    let private = free_address();
    let key = "a".repeat(64);
    let daemon = gateway(public, private, &key).await;
    let config = json!({
        "private_url": format!("http://{private}"),
        "public_url": "https://share.example.com",
        "key": key,
    });
    let configure = || {
        client
            .put(format!("{owner}/config"))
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
    let _daemon = gateway(public, private, &key).await;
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
    periodic.abort();
    task.abort();
}
