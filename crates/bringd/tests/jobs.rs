//! Background jobs and metadata over the HTTP API.

mod common;

use std::fs;
use std::path::PathBuf;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use bring_core::RelPath;
use bringd::store;
use common::{start_with, wait_for};
use serde_json::{Value, json};

fn png() -> Vec<u8> {
    let img = image::RgbImage::from_pixel(32, 32, image::Rgb([9, 9, 9]));
    let mut buf = std::io::Cursor::new(Vec::new());
    img.write_to(&mut buf, image::ImageFormat::Png).unwrap();
    buf.into_inner()
}

#[tokio::test]
async fn jobs_are_listed_set_and_files_show_their_metadata() {
    let t = start_with(tempfile::tempdir().unwrap(), |c| {
        c.ffmpeg = PathBuf::from("/nonexistent/ffmpeg");
    })
    .await;
    fs::write(t.root.join("DCIM/plain.png"), png()).unwrap();
    let path = RelPath::new("DCIM/plain.png").unwrap();
    wait_for(&t.ring, "hashed", |c| {
        store::file_by_path(c, &path)
            .unwrap()
            .is_some_and(|r| r.blake3.is_some())
    })
    .await;
    let id = store::file_by_path(&t.ring.db.lock(), &path)
        .unwrap()
        .unwrap()
        .id;

    // The picture has no Exif: its metadata job finds nothing, and says so.
    let mut fm: Value = Value::Null;
    for _ in 0..200 {
        let (st, v) = t
            .get_json::<Value>(&format!("/api/v1/files/{id}/meta"))
            .await;
        assert_eq!(st, StatusCode::OK);
        fm = v;
        if fm["indexed"]["status"] == "none" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(fm["kind"], "image");
    assert_eq!(fm["indexed"]["status"], "none", "{fm}");
    assert_eq!(fm["all"], json!([]));

    let (st, jobs) = t.get_json::<Value>("/api/v1/jobs").await;
    assert_eq!(st, StatusCode::OK);
    let ids: Vec<&str> = jobs["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|j| j["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["library", "hash", "meta-image", "meta-video", "meta-audio"]
    );
    assert_eq!(jobs["slots"], 1);
    assert_eq!(jobs["new_schemas"], 0);
    assert_eq!(jobs["jobs"][2]["done"], 1);

    let (st, _, body) = t
        .call(
            Request::put("/api/v1/jobs").header(header::CONTENT_TYPE, "application/json"),
            json!({"slots": 3, "jobs": {"meta-audio": {"paused": true, "workers": 2}}}).to_string(),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let jobs: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(jobs["slots"], 3);
    assert_eq!(jobs["jobs"][4]["paused"], true);
    assert_eq!(jobs["jobs"][4]["state"], "paused");
    assert_eq!(jobs["jobs"][4]["workers"], 2);

    let (st, errs) = t.get_json::<Value>("/api/v1/jobs/meta-image/errors").await;
    assert_eq!((st, errs), (StatusCode::OK, json!([])));
    let (st, _) = t.get_json::<Value>("/api/v1/jobs/nope/errors").await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, r) = t
        .post_json::<Value>("/api/v1/jobs/hash/retry", &json!({}))
        .await;
    assert_eq!((st, &r["retried"]), (StatusCode::OK, &json!(0)));

    let (st, s) = t.get_json::<Value>("/api/v1/meta/schemas").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(s["schemas"], json!([]));
    assert!(
        s["targets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == "taken_at")
    );
    let (st, _, _) = t
        .call(
            Request::put("/api/v1/meta/schemas/77")
                .header(header::CONTENT_TYPE, "application/json"),
            json!({"fields": []}).to_string(),
        )
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _, _) = t
        .call(
            Request::post("/api/v1/jobs/meta-image/rebuild"),
            Body::empty(),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, _, _) = t
        .call(Request::post("/api/v1/jobs/hash/rebuild"), Body::empty())
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}
