//! 内容监听器只解析不可变版本中的路径，发布指针变更不会复用上一个版本的缓存。

use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, Method, Request, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};
use tower::ServiceExt as _;
use tower_http::services::ServeFile;

use crate::http::Shared;

const MAX_PATH_BYTES: usize = 8192;
const INDEX: &str = "index.html";
const CONTENT_POLICY: &str = "sandbox allow-scripts allow-forms allow-popups; object-src 'none'; worker-src 'none'; frame-ancestors 'none'";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mount<'a> {
    Preview(&'a str),
    Live(&'a str),
}

#[derive(Debug, PartialEq, Eq)]
struct Location<'a> {
    mount: Mount<'a>,
    relative: String,
    slash: bool,
}

fn hex(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

fn decode_segment(segment: &str) -> Option<String> {
    if segment.is_empty() {
        return None;
    }
    let mut decoded = Vec::with_capacity(segment.len());
    let mut encoded = segment.bytes();
    while let Some(byte) = encoded.next() {
        let byte = if byte == b'%' {
            (hex(encoded.next()?)? << 4) | hex(encoded.next()?)?
        } else {
            byte
        };
        // 分隔符只从 URL 的明文斜杠取得；单个编码片段不能变成新的路径层级。
        if byte == b'/' || byte == b'\\' || byte.is_ascii_control() {
            return None;
        }
        decoded.push(byte);
    }
    String::from_utf8(decoded).ok()
}

fn parse_location(path: &str) -> Option<Location<'_>> {
    if path.len() > MAX_PATH_BYTES {
        return None;
    }
    let mut parts = path.strip_prefix('/')?.splitn(3, '/');
    let kind = parts.next()?;
    let key = parts.next()?;
    let mount = match kind {
        "preview" if super::id_valid(key) => Mount::Preview(key),
        "sites" if super::management::valid_slug(key) => Mount::Live(key),
        _ => return None,
    };
    let suffix = parts.next().unwrap_or_default();
    let slash = path.ends_with('/');
    let relative = suffix.strip_suffix('/').unwrap_or(suffix);
    let relative = if suffix.is_empty() {
        String::new()
    } else {
        let segments = relative
            .split('/')
            .map(decode_segment)
            .collect::<Option<Vec<_>>>()?;
        let relative = segments.join("/");
        if !super::archive::safe_path(&relative) {
            return None;
        }
        relative
    };
    Some(Location {
        mount,
        relative,
        slash,
    })
}

fn accepts_document(headers: &HeaderMap) -> bool {
    if headers
        .get("sec-fetch-dest")
        .is_some_and(|dest| dest != "document")
    {
        return false;
    }
    headers
        .get_all(header::ACCEPT)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|media| {
            let mut parts = media.split(';').map(str::trim);
            parts
                .next()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("text/html"))
                && parts.all(|parameter| {
                    !parameter.split_once('=').is_some_and(|(name, value)| {
                        name.trim().eq_ignore_ascii_case("q")
                            && !value
                                .trim()
                                .parse::<f32>()
                                .is_ok_and(|q| q > 0.0 && q <= 1.0)
                    })
                })
        })
}

#[derive(Debug)]
enum Entry {
    File(PathBuf),
    Directory(PathBuf),
    Missing,
    Unservable,
}

async fn inspect(root: &Path, relative: &str) -> Entry {
    let mut path = root.to_owned();
    let mut segments = relative.split('/').peekable();
    while let Some(segment) = segments.next() {
        path.push(segment);
        let metadata = match tokio::fs::symlink_metadata(&path).await {
            Ok(value) => value,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Entry::Missing,
            Err(_) => return Entry::Unservable,
        };
        if metadata.is_dir() {
            continue;
        }
        // 版本写入后不可修改，路径上的链接和非普通文件都不参与目录与 SPA 回退。
        return if metadata.is_file() && segments.peek().is_none() {
            Entry::File(path)
        } else {
            Entry::Unservable
        };
    }
    Entry::Directory(path)
}

#[derive(Debug)]
enum Target {
    File(PathBuf),
    AddSlash,
    NotFound,
}

async fn resolve(root: &Path, location: &Location<'_>, fallback: bool) -> Target {
    let exact = if location.relative.is_empty() {
        Entry::Directory(root.to_owned())
    } else {
        inspect(root, &location.relative).await
    };
    match exact {
        Entry::File(path) if !location.slash => return Target::File(path),
        Entry::Directory(directory) => match inspect(&directory, INDEX).await {
            Entry::File(_) if !location.slash => return Target::AddSlash,
            Entry::File(path) => return Target::File(path),
            Entry::Missing => {}
            _ => return Target::NotFound,
        },
        Entry::Missing => {}
        _ => return Target::NotFound,
    }
    if fallback
        && Path::new(&location.relative).extension().is_none()
        && let Entry::File(path) = inspect(root, INDEX).await
    {
        return Target::File(path);
    }
    Target::NotFound
}

fn content_headers(response: &mut Response, cache_control: &'static str) {
    let headers = response.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(cache_control),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CONTENT_POLICY),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    headers.insert(
        header::VARY,
        HeaderValue::from_static("Accept, Sec-Fetch-Dest"),
    );
}

fn version_etag(version: &str, relative: &Path) -> String {
    let mut hasher = Sha256::new();
    hasher.update(version.as_bytes());
    for part in relative.components() {
        hasher.update(b"\0");
        hasher.update(part.as_os_str().to_string_lossy().as_bytes());
    }
    format!(
        "\"{}\"",
        assemble_protocol::primitives::to_hex(&hasher.finalize())
    )
}

fn fresh(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .any(|tag| tag == "*" || tag.trim_start_matches("W/") == etag)
}

async fn stream_file(path: PathBuf, method: Method, headers: &HeaderMap, etag: &str) -> Response {
    if fresh(headers, etag) {
        return StatusCode::NOT_MODIFIED.into_response();
    }
    let mut request = Request::builder().method(method).uri("/");
    // 时间条件不能跨正式指针使用，回退到旧版本的文件更新时间可能更早。
    if let Some(range) = headers.get(header::RANGE)
        && headers
            .get(header::IF_RANGE)
            .is_none_or(|condition| condition.as_bytes() == etag.as_bytes())
    {
        request = request.header(header::RANGE, range);
    }
    let request = request
        .body(Body::empty())
        .expect("the fixed file request is valid");
    let mut response = ServeFile::new(path)
        .oneshot(request)
        .await
        .expect("file service converts I/O errors into HTTP responses")
        .into_response();
    let headers = response.headers_mut();
    headers.remove(header::LAST_MODIFIED);
    if headers
        .get(header::CONTENT_TYPE)
        .is_some_and(|value| value == "text/html")
    {
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        );
    }
    response
}

async fn load_version(
    state: &Shared,
    mount: Mount<'_>,
) -> Result<Option<(String, bool)>, sqlx::Error> {
    match mount {
        Mount::Preview(preview_key) => sqlx::query_as("SELECT id, spa FROM static_site_versions WHERE preview_key = ?")
            .bind(preview_key)
            .fetch_optional(&state.pool)
            .await,
        Mount::Live(slug) => sqlx::query_as(
            "SELECT v.id, v.spa FROM static_sites s JOIN static_site_versions v ON v.id = s.live_version_id AND v.site_id = s.id WHERE s.slug = ?",
        )
        .bind(slug)
        .fetch_optional(&state.pool)
        .await,
    }
}

/// 只在校验 Host 的独立内容监听器上调用。使用相对重定向，地址不来自请求头。
pub(super) async fn serve(
    state: &Shared,
    method: Method,
    uri: Uri,
    headers: &HeaderMap,
) -> Response {
    // 文件打开后由响应体持有句柄。在此之前，移除旧版须等待已选中的请求完成查找。
    let _files = state.sites.delivery.read().await;
    let (mut response, cache) = serve_inner(state, method, &uri, headers).await;
    content_headers(&mut response, cache);
    response
}

async fn serve_inner(
    state: &Shared,
    method: Method,
    uri: &Uri,
    headers: &HeaderMap,
) -> (Response, &'static str) {
    let no_store = |status: StatusCode| (status.into_response(), "no-store");
    if method != Method::GET && method != Method::HEAD {
        let (mut response, cache) = no_store(StatusCode::METHOD_NOT_ALLOWED);
        response
            .headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
        return (response, cache);
    }
    let Some(location) = parse_location(uri.path()) else {
        return no_store(StatusCode::NOT_FOUND);
    };
    let (version, spa) = match load_version(state, location.mount).await {
        Ok(Some(version)) => version,
        Ok(None) => return no_store(StatusCode::NOT_FOUND),
        Err(_) => return no_store(StatusCode::INTERNAL_SERVER_ERROR),
    };
    if !super::id_valid(&version) {
        return no_store(StatusCode::INTERNAL_SERVER_ERROR);
    }
    let Entry::Directory(root) = inspect(
        &state.config.data_dir,
        &format!("static-sites/versions/{version}/files"),
    )
    .await
    else {
        return no_store(StatusCode::NOT_FOUND);
    };
    match resolve(&root, &location, spa && accepts_document(headers)).await {
        Target::File(file) => {
            let relative = file
                .strip_prefix(&root)
                .expect("the resolved file is under its version");
            let etag = version_etag(&version, relative);
            let cache = match location.mount {
                Mount::Preview(_) => "private, no-store",
                Mount::Live(_) => "no-cache",
            };
            let mut response = stream_file(file, method, headers, &etag).await;
            if !response.status().is_success() && response.status() != StatusCode::NOT_MODIFIED {
                return (response, "no-store");
            }
            response.headers_mut().insert(
                header::ETAG,
                HeaderValue::from_str(&etag).expect("hexadecimal ETag is valid"),
            );
            (response, cache)
        }
        Target::AddSlash => {
            let mut target = format!("{}/", uri.path());
            if let Some(query) = uri.query() {
                target.push('?');
                target.push_str(query);
            }
            let Ok(target) = HeaderValue::from_str(&target) else {
                return no_store(StatusCode::NOT_FOUND);
            };
            let (mut response, cache) = no_store(StatusCode::PERMANENT_REDIRECT);
            response.headers_mut().insert(header::LOCATION, target);
            (response, cache)
        }
        Target::NotFound => no_store(StatusCode::NOT_FOUND),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    #[test]
    fn url_paths_decode_once_and_preserve_safe_utf8_and_plus_signs() {
        assert_eq!(
            parse_location("/sites/my-project/%E7%B4%A0%E6%9D%90/e+f.js"),
            Some(Location {
                mount: Mount::Live("my-project"),
                relative: "素材/e+f.js".to_owned(),
                slash: false,
            })
        );
        assert!(parse_location("/sites/my-project").is_some());
        assert!(parse_location("/sites/my-project/").is_some());
        for path in [
            "/sites/my-project//",
            "/sites/my-project/a//b",
            "/sites/my-project/%2F",
            "/sites/my-project/a%5cb",
            "/sites/my-project/a/%2e%2e/c",
            "/sites/my-project/%FF",
            "/sites/my-project/%2",
            "/sites/my-project/%GG",
            "/sites/my-project/%00",
            "/sites/%6Dy-project/index.html",
            "/preview/short/index.html",
        ] {
            assert!(parse_location(path).is_none(), "{path}");
        }
    }

    #[tokio::test]
    async fn version_delivery_resolves_directory_indexes_and_only_falls_back_for_documents() {
        let root = tempfile::tempdir().unwrap();
        tokio::fs::create_dir(root.path().join("docs"))
            .await
            .unwrap();
        tokio::fs::write(root.path().join("index.html"), "home")
            .await
            .unwrap();
        tokio::fs::write(root.path().join("docs/index.html"), "docs")
            .await
            .unwrap();
        let get = |path| parse_location(path).unwrap();
        assert!(matches!(
            resolve(root.path(), &get("/sites/demo/docs"), false).await,
            Target::AddSlash
        ));
        assert!(
            matches!(resolve(root.path(), &get("/sites/demo/docs/"), false).await, Target::File(p) if p.ends_with("docs/index.html"))
        );
        let missing = get("/sites/demo/route/profile");
        assert!(matches!(
            resolve(root.path(), &missing, false).await,
            Target::NotFound
        ));
        let mut headers = HeaderMap::new();
        headers.insert(
            header::ACCEPT,
            HeaderValue::from_static("text/html,application/xhtml+xml"),
        );
        headers.insert("sec-fetch-dest", HeaderValue::from_static("document"));
        assert!(
            matches!(resolve(root.path(), &missing, accepts_document(&headers)).await, Target::File(p) if p == root.path().join(INDEX))
        );
        assert!(matches!(
            resolve(
                root.path(),
                &get("/sites/demo/missing.js"),
                accepts_document(&headers)
            )
            .await,
            Target::NotFound
        ));
        headers.insert("sec-fetch-dest", HeaderValue::from_static("script"));
        assert!(matches!(
            resolve(root.path(), &missing, accepts_document(&headers)).await,
            Target::NotFound
        ));
        headers.remove("sec-fetch-dest");
        headers.insert(
            header::ACCEPT,
            HeaderValue::from_static("text/html; q=0, */*;q=1"),
        );
        assert!(!accepts_document(&headers));
    }

    #[tokio::test]
    async fn streams_range_and_head_and_revalidates_against_the_selected_version() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("index.html");
        tokio::fs::write(&file, b"hello site").await.unwrap();
        let etag = version_etag("version-new", Path::new(INDEX));
        let old_etag = version_etag("version-old", Path::new(INDEX));
        assert_ne!(etag, old_etag);
        let mut headers = HeaderMap::new();
        headers.insert(
            header::IF_NONE_MATCH,
            HeaderValue::from_str(&old_etag).unwrap(),
        );
        headers.insert(header::RANGE, HeaderValue::from_static("bytes=0-4"));
        let response = stream_file(file.clone(), Method::GET, &headers, &etag).await;
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes 0-4/10");
        assert_eq!(to_bytes(response.into_body(), 64).await.unwrap(), "hello");
        headers.insert(header::IF_RANGE, HeaderValue::from_str(&old_etag).unwrap());
        let response = stream_file(file.clone(), Method::HEAD, &headers, &etag).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_LENGTH], "10");
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "text/html; charset=utf-8"
        );
        assert!(!response.headers().contains_key(header::LAST_MODIFIED));
        assert!(to_bytes(response.into_body(), 64).await.unwrap().is_empty());
        headers.insert(
            header::IF_NONE_MATCH,
            HeaderValue::from_str(&format!("W/{etag}")).unwrap(),
        );
        assert_eq!(
            stream_file(file, Method::GET, &headers, &etag)
                .await
                .status(),
            StatusCode::NOT_MODIFIED
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn refuses_links_in_any_component_without_spa_fallback() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        tokio::fs::write(root.path().join(INDEX), "safe index")
            .await
            .unwrap();
        tokio::fs::write(outside.path().join("other.html"), "unrelated content")
            .await
            .unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("alias")).unwrap();
        let location = parse_location("/sites/demo/alias/other.html").unwrap();
        assert!(matches!(
            resolve(root.path(), &location, true).await,
            Target::NotFound
        ));
    }
}
