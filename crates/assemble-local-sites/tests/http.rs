//! 对着真实 IPv4 监听核验内容边界和停止行为，不使用路由替身。
#![allow(clippy::pedantic)]

use std::path::Path;
use std::time::Duration;

use assemble_local_sites::{Error, LocalSites, ServiceView};
use reqwest::{Client, StatusCode};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn client() -> Client {
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap()
}

fn base(service: &ServiceView) -> String {
    format!("http://127.0.0.1:{}", service.port)
}

fn write(root: &Path, name: &str, body: &str) {
    let path = root.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

async fn raw(service: &ServiceView, path: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", service.port))
        .await
        .unwrap();
    stream
        .write_all(
            format!(
                "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
                service.port
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), stream.read_to_end(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    String::from_utf8(bytes).unwrap()
}

#[tokio::test]
async fn parent_child_and_concurrent_duplicate_roots_have_independent_lifetimes() {
    let directory = tempfile::tempdir().unwrap();
    write(directory.path(), "index.html", "parent");
    write(directory.path(), "child/index.html", "child");
    let sites = LocalSites::new();
    let (first, second) = tokio::join!(
        sites.start(directory.path().to_owned()),
        sites.start(directory.path().join("child/.."))
    );
    let parent = first.unwrap();
    assert_eq!(parent, second.unwrap());
    let child = sites.start(directory.path().join("child")).await.unwrap();
    assert_ne!(parent.port, child.port);
    assert_eq!(sites.list().await.len(), 2);
    assert_eq!(
        parent.name,
        directory.path().file_name().unwrap().to_str().unwrap()
    );
    assert!(parent.urls.contains(&format!("{}/", base(&parent))));
    let client = client();
    assert_eq!(
        client
            .get(format!("{}/", base(&parent)))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        "parent"
    );
    assert_eq!(
        client
            .get(format!("{}/child/", base(&parent)))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        "child"
    );
    assert_eq!(
        client
            .get(format!("{}/", base(&child)))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        "child"
    );
    sites.stop(&child.id).await.unwrap();
    assert!(TcpStream::connect(("127.0.0.1", child.port)).await.is_err());
    assert_eq!(sites.list().await, vec![parent.clone()]);
    assert!(
        client
            .get(format!("{}/", base(&parent)))
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    assert!(matches!(sites.stop(&child.id).await, Err(Error::NotFound)));
    sites.shutdown().await;
    assert!(sites.list().await.is_empty());
    assert!(
        TcpStream::connect(("127.0.0.1", parent.port))
            .await
            .is_err()
    );
    assert!(matches!(
        sites.start(directory.path().to_owned()).await,
        Err(Error::Stopped)
    ));
}

#[tokio::test]
async fn directory_listing_escapes_names_links_unicode_and_redirects_for_relative_assets() {
    let directory = tempfile::tempdir().unwrap();
    write(directory.path(), "文件夹/a b & c.txt", "space and unicode");
    write(directory.path(), ".env", "SECRET");
    write(directory.path(), ".git/config", "SECRET");
    std::fs::create_dir(directory.path().join("example.test")).unwrap();
    let sites = LocalSites::new();
    let service = sites.start(directory.path().to_owned()).await.unwrap();
    let client = client();
    let redirect = raw(&service, "//example.test").await.to_ascii_lowercase();
    assert!(redirect.contains("location: /example.test/\r\n"));
    assert!(!redirect.contains("location: //"));
    let listing = client
        .get(format!("{}/", base(&service)))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(listing.contains("文件夹/"));
    assert!(listing.contains("%E6%96%87%E4%BB%B6%E5%A4%B9/"));
    assert!(!listing.contains(".env"));
    assert!(!listing.contains(".git"));
    let redirect = client
        .get(format!(
            "{}/%E6%96%87%E4%BB%B6%E5%A4%B9?x=1",
            base(&service)
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(redirect.status(), StatusCode::PERMANENT_REDIRECT);
    assert_eq!(
        redirect.headers()["location"],
        "/%E6%96%87%E4%BB%B6%E5%A4%B9/?x=1"
    );
    let listing = client
        .get(format!("{}/%E6%96%87%E4%BB%B6%E5%A4%B9/", base(&service)))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(listing.contains("a b &amp; c.txt"));
    assert!(listing.contains("a%20b%20%26%20c%2Etxt"));
    assert_eq!(
        client
            .get(format!(
                "{}/%E6%96%87%E4%BB%B6%E5%A4%B9/a%20b%20%26%20c.txt",
                base(&service)
            ))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        "space and unicode"
    );
    sites.shutdown().await;
}

#[tokio::test]
async fn get_head_range_and_read_only_methods_have_correct_http_semantics() {
    let directory = tempfile::tempdir().unwrap();
    write(directory.path(), "index.html", "<h1>Hello</h1>");
    write(directory.path(), "asset.js", "0123456789");
    let sites = LocalSites::new();
    let service = sites.start(directory.path().to_owned()).await.unwrap();
    let client = client();
    let head = client
        .head(format!("{}/asset.js", base(&service)))
        .send()
        .await
        .unwrap();
    assert_eq!(head.status(), StatusCode::OK);
    assert_eq!(head.headers()["content-length"], "10");
    assert!(
        head.headers()["content-type"]
            .to_str()
            .unwrap()
            .contains("javascript")
    );
    assert_eq!(head.headers()["x-content-type-options"], "nosniff");
    assert_eq!(head.bytes().await.unwrap().len(), 0);
    for (range, expected, content_range) in [
        ("bytes=2-4", "234", "bytes 2-4/10"),
        ("bytes=-3", "789", "bytes 7-9/10"),
        ("bytes=8-", "89", "bytes 8-9/10"),
    ] {
        let response = client
            .get(format!("{}/asset.js", base(&service)))
            .header("Range", range)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.headers()["content-range"], content_range);
        assert_eq!(response.text().await.unwrap(), expected);
    }
    let invalid = client
        .get(format!("{}/asset.js", base(&service)))
        .header("Range", "bytes=99-100")
        .send()
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    for method in [
        reqwest::Method::POST,
        reqwest::Method::PUT,
        reqwest::Method::DELETE,
    ] {
        let response = client
            .request(method, format!("{}/asset.js", base(&service)))
            .body("overwrite")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(response.headers()["allow"], "GET, HEAD");
    }
    assert_eq!(
        std::fs::read_to_string(directory.path().join("asset.js")).unwrap(),
        "0123456789"
    );
    let forged = client
        .get(format!("{}/asset.js", base(&service)))
        .header("Host", format!("attacker.example:{}", service.port))
        .send()
        .await
        .unwrap();
    assert_eq!(forged.status(), StatusCode::FORBIDDEN);
    sites.shutdown().await;
}

#[tokio::test]
async fn hidden_and_traversal_requests_are_rejected_without_exposing_paths() {
    let parent = tempfile::tempdir().unwrap();
    write(parent.path(), "secret.txt", "SECRET");
    std::fs::create_dir(parent.path().join("public")).unwrap();
    write(parent.path(), "public/.env", "SECRET");
    write(parent.path(), "public/GIT~1/config", "SECRET");
    let sites = LocalSites::new();
    let service = sites.start(parent.path().join("public")).await.unwrap();
    for path in [
        "/../secret.txt",
        "/%2e%2e/secret.txt",
        "/..%2fsecret.txt",
        "/.env",
        "/%2eenv",
        "/a%5c..%5csecret.txt",
        "/C:%5csecret.txt",
        "/nul%00.txt",
        "/CON.txt",
        "/COM1",
        "/GIT~1/config",
        "/x%zz",
    ] {
        let response = raw(&service, path).await;
        assert!(!response.starts_with("HTTP/1.1 200"), "{path}");
        assert!(!response.contains("SECRET"), "{path}");
        assert!(!response.contains(parent.path().to_str().unwrap()));
    }
    sites.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn symbolic_links_are_never_followed_inside_or_outside_the_root() {
    use std::os::unix::fs::symlink;
    let directory = tempfile::tempdir().unwrap();
    write(directory.path(), "secret.txt", "SECRET");
    write(directory.path(), "public/.env", "SECRET");
    write(directory.path(), "public/safe.txt", "safe");
    symlink(
        directory.path().join("secret.txt"),
        directory.path().join("public/leak.txt"),
    )
    .unwrap();
    symlink(directory.path(), directory.path().join("public/escape")).unwrap();
    symlink(".env", directory.path().join("public/hidden.txt")).unwrap();
    symlink("safe.txt", directory.path().join("public/alias.txt")).unwrap();
    let sites = LocalSites::new();
    let service = sites.start(directory.path().join("public")).await.unwrap();
    for path in [
        "/leak.txt",
        "/escape/secret.txt",
        "/hidden.txt",
        "/alias.txt",
    ] {
        let response = raw(&service, path).await;
        assert!(!response.starts_with("HTTP/1.1 200"));
        assert!(!response.contains("SECRET"));
    }
    let listing = client()
        .get(format!("{}/", base(&service)))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(listing.contains("safe.txt"));
    assert!(!listing.contains("leak.txt"));
    assert!(!listing.contains("alias.txt"));
    sites.shutdown().await;
}

#[tokio::test]
async fn stop_closes_incomplete_requests_and_large_streams_and_releases_the_port() {
    let directory = tempfile::tempdir().unwrap();
    let file = std::fs::File::create(directory.path().join("large.bin")).unwrap();
    file.set_len(64 * 1024 * 1024).unwrap();
    let sites = LocalSites::new();
    let service = sites.start(directory.path().to_owned()).await.unwrap();
    let mut incomplete = TcpStream::connect(("127.0.0.1", service.port))
        .await
        .unwrap();
    incomplete
        .write_all(b"GET / HTTP/1.1\r\nHost: ")
        .await
        .unwrap();
    let mut large = TcpStream::connect(("127.0.0.1", service.port))
        .await
        .unwrap();
    large
        .write_all(
            format!(
                "GET /large.bin HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
                service.port
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut buffer = [0; 1024];
    assert!(large.read(&mut buffer).await.unwrap() > 0);
    tokio::time::timeout(Duration::from_secs(3), sites.stop(&service.id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), incomplete.read(&mut buffer))
            .await
            .unwrap()
            .unwrap_or(0),
        0
    );
    let mut remaining = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(2), large.read_to_end(&mut remaining))
        .await
        .unwrap();
    assert!(remaining.len() < 64 * 1024 * 1024);
    assert!(
        TcpStream::connect(("127.0.0.1", service.port))
            .await
            .is_err()
    );
    sites.shutdown().await;
}

#[tokio::test]
async fn invalid_folder_does_not_create_a_service_or_expose_a_path_in_the_error() {
    let directory = tempfile::tempdir().unwrap();
    write(directory.path(), "file.txt", "file");
    let sites = LocalSites::new();
    let error = sites
        .start(directory.path().join("file.txt"))
        .await
        .unwrap_err();
    assert_eq!(error.code(), "LOCAL_SITES_INVALID_FOLDER");
    assert!(
        !error
            .to_string()
            .contains(directory.path().to_str().unwrap())
    );
    assert!(sites.list().await.is_empty());
    sites.shutdown().await;
}
