use std::io::{Cursor, Write};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use image::{ImageFormat, RgbImage};
use serde_json::{Value, json};
use server::{Config, router};
use tower::ServiceExt;
use zip::write::SimpleFileOptions;

const PASSWORD: &str = "a long test password";

fn app(dir: &tempfile::TempDir) -> Router {
    router(Config { data: dir.path().join("data"), web: dir.path().join("web"), password: PASSWORD.into() })
        .unwrap()
}

fn picture(i: u32) -> Vec<u8> {
    let image = RgbImage::from_fn(60, 80, |x, _| image::Rgb([(i * 37) as u8, (i * 91) as u8, (x + i) as u8]));
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, ImageFormat::Jpeg).unwrap();
    bytes.into_inner()
}

fn zip(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in files {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn posts(ids: std::ops::Range<u32>) -> (String, Vec<u8>) {
    let media = |i| json!({"uri": uri(i), "creation_timestamp": 1_600_000_000 + i * 86_400, "title": ""});
    let list: Vec<Value> = ids.map(|i| json!({"title": "\u{00d0}\u{0097}", "media": [media(i)]})).collect();
    ("your_instagram_activity/media/posts_1.json".into(), serde_json::to_vec(&list).unwrap())
}

fn uri(i: u32) -> String {
    format!("media/posts/202001/{i}.jpg")
}

fn photos(ids: std::ops::Range<u32>) -> Vec<(String, Vec<u8>)> {
    ids.map(|i| (uri(i), picture(i))).collect()
}

async fn call(
    app: &Router,
    method: &str,
    path: &str,
    password: &str,
    body: Vec<u8>,
) -> (StatusCode, Vec<u8>) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {password}"))
        .body(Body::from(body))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    (response.status(), to_bytes(response.into_body(), usize::MAX).await.unwrap().to_vec())
}

async fn import(app: &Router, archives: Vec<Vec<u8>>) -> Value {
    for archive in archives {
        assert_eq!(call(app, "POST", "/api/archives", PASSWORD, archive).await.0, StatusCode::CREATED);
    }
    assert_eq!(call(app, "POST", "/api/import", PASSWORD, vec![]).await.0, StatusCode::ACCEPTED);
    for _ in 0..600 {
        let status: Value =
            serde_json::from_slice(&call(app, "GET", "/api/import", PASSWORD, vec![]).await.1).unwrap();
        if status["state"] == "done" || status["state"] == "failed" {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("import did not finish");
}

async fn map(app: &Router) -> Value {
    serde_json::from_slice(&call(app, "GET", "/api/map", "", vec![]).await.1).unwrap()
}

#[tokio::test]
async fn imports_split_archive_and_publishes_map() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(&dir);
    let mut second = photos(6..12);
    second.push(("media/posts/202001/12.jpg".into(), b"broken".to_vec()));
    let status = import(&app, vec![zip(&[vec![posts(0..13)], photos(0..6)].concat()), zip(&second)]).await;
    assert_eq!(status, json!({"state": "done", "added": 12, "skipped": 1, "total": 12}));

    let map = map(&app).await;
    let list = map["photos"].as_array().unwrap();
    let cells = map["cells"].as_array().unwrap();
    assert_eq!((list.len(), cells.len()), (12, 12));
    assert_eq!(list[0]["title"], "З");
    let layouts = map["layouts"].as_array().unwrap();
    assert_eq!(layouts.len(), 5);
    for layout in layouts {
        let mut order: Vec<u64> = layout.as_array().unwrap().iter().map(|i| i.as_u64().unwrap()).collect();
        order.sort_unstable();
        assert_eq!(order, (0..12).collect::<Vec<_>>());
    }

    let photo = &list[0];
    let (x, y) = (cells[0][0].as_i64().unwrap(), cells[0][1].as_i64().unwrap());
    for (layout, level, side) in [(0, 0, 32), (2, 1, 8), (4, 2, 2)] {
        let path = format!(
            "/tiles/{}/{layout}/{level}/{}_{}.jpg",
            map["version"],
            x.div_euclid(side),
            y.div_euclid(side)
        );
        let (code, bytes) = call(&app, "GET", &path, "", vec![]).await;
        assert_eq!(code, StatusCode::OK, "{path}");
        assert_eq!(image::load_from_memory(&bytes).unwrap().width(), 1024);
    }
    let (code, bytes) = call(&app, "GET", &format!("/photos/{}.jpg", photo["id"]), "", vec![]).await;
    assert_eq!(code, StatusCode::OK);
    assert!(!bytes.windows(4).any(|w| w == b"Exif"));
    assert_eq!(std::fs::read_dir(dir.path().join("data/incoming")).unwrap().count(), 0);
}

#[tokio::test]
async fn second_import_only_adds_new_photos() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(&dir);
    let archive = |n| zip(&[vec![posts(0..n)], photos(0..n)].concat());
    import(&app, vec![archive(10)]).await;
    let before = map(&app).await;
    assert_eq!(import(&app, vec![archive(10)]).await["added"], 0);
    assert_eq!(map(&app).await, before);
    let status = import(&app, vec![archive(15)]).await;
    assert_eq!((&status["added"], &status["total"]), (&json!(5), &json!(15)));
    assert_eq!(map(&app).await["photos"].as_array().unwrap().len(), 15);
}

#[tokio::test]
async fn rejects_strangers_and_bad_archives() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(&dir);
    assert_eq!(map(&app).await, json!({"version": 0, "cells": [], "photos": [], "layouts": []}));
    for (method, path) in [
        ("POST", "/api/archives"),
        ("DELETE", "/api/archives"),
        ("POST", "/api/import"),
        ("GET", "/api/import"),
    ] {
        assert_eq!(
            call(&app, method, path, "wrong", vec![]).await.0,
            StatusCode::UNAUTHORIZED,
            "{method} {path}"
        );
    }
    assert_eq!(call(&app, "POST", "/api/import", PASSWORD, vec![]).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(import(&app, vec![b"not a zip".to_vec()]).await["state"], "failed");
    assert_eq!(import(&app, vec![zip(&photos(0..2))]).await["state"], "failed");
    for path in ["/photos/../photos.db", "/photos/%2e%2e/photos.db", "/tiles/..%2fphotos.db"] {
        let (code, bytes) = call(&app, "GET", path, "", vec![]).await;
        assert!(code != StatusCode::OK || !bytes.starts_with(b"SQLite"), "{path}");
    }
}

#[tokio::test]
async fn interrupted_uploads_leave_nothing_behind() {
    let dir = tempfile::tempdir().unwrap();
    let incoming = dir.path().join("data/incoming");
    std::fs::create_dir_all(&incoming).unwrap();
    std::fs::write(incoming.join("upload.part"), b"left by a crash").unwrap();
    let app = app(&dir);
    let count = || std::fs::read_dir(&incoming).unwrap().count();
    assert_eq!(count(), 0);

    let chunks = [Ok(vec![0u8; 1000]), Err(std::io::Error::other("connection lost"))];
    let request = Request::post("/api/archives")
        .header("authorization", format!("Bearer {PASSWORD}"))
        .body(Body::from_stream(futures_util::stream::iter(chunks)))
        .unwrap();
    assert!(!app.clone().oneshot(request).await.unwrap().status().is_success());
    assert_eq!(count(), 0);

    call(&app, "POST", "/api/archives", PASSWORD, vec![1]).await;
    assert_eq!(count(), 1);
    call(&app, "DELETE", "/api/archives", PASSWORD, vec![]).await;
    assert_eq!(count(), 0);
}

#[tokio::test]
async fn old_pages_are_not_reused_after_a_deploy() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("web")).unwrap();
    std::fs::write(dir.path().join("web/index.html"), "<!doctype html>").unwrap();
    std::fs::write(dir.path().join("web/web-1a2b.js"), "").unwrap();
    let app = app(&dir);
    for (path, code, cache) in [
        ("/", StatusCode::OK, "no-cache"),
        ("/index.html", StatusCode::OK, "no-cache"),
        ("/upload", StatusCode::OK, "no-cache"),
        ("/web-1a2b.js", StatusCode::OK, "public, max-age=31536000, immutable"),
        ("/web-old.js", StatusCode::NOT_FOUND, "no-store"),
        ("/tiles/9/0/0_0.jpg", StatusCode::NOT_FOUND, "no-store"),
    ] {
        let response = app.clone().oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(
            (response.status(), response.headers()["cache-control"].to_str().unwrap()),
            (code, cache),
            "{path}"
        );
    }
}

/// The first release had one layout, stored in the table of photos.
#[tokio::test]
async fn old_database_gets_all_layouts() {
    let dir = tempfile::tempdir().unwrap();
    import(&app(&dir), vec![zip(&[vec![posts(0..10)], photos(0..10)].concat())]).await;
    let db = rusqlite::Connection::open(dir.path().join("data/photos.db")).unwrap();
    let middle = "SELECT group_concat(photo) FROM (SELECT photo FROM places WHERE layout = 2 ORDER BY cell)";
    let before: String = db.query_row(middle, [], |r| r.get(0)).unwrap();
    db.execute_batch(
        "ALTER TABLE photos ADD COLUMN cell INTEGER;
        ALTER TABLE photos ADD COLUMN x INTEGER;
        ALTER TABLE photos ADD COLUMN y INTEGER;
        UPDATE photos SET x = 0, y = 0, cell = (SELECT cell FROM places WHERE photo = id AND layout = 2);
        DROP TABLE places;
        PRAGMA user_version = 0;",
    )
    .unwrap();

    let app = app(&dir);
    for _ in 0..600 {
        if map(&app).await["version"] == 2 {
            let after: String = db.query_row(middle, [], |r| r.get(0)).unwrap();
            assert_eq!(after, before);
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the map was not redrawn");
}
