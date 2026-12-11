//! 请求路径只在已经打开的根目录句柄内解析；不把请求拼回环境绝对路径。
use std::fmt::Write as _;
use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions};
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

#[derive(Clone)]
struct Shared {
    root: Arc<Dir>,
    port: u16,
}

pub(crate) fn router(root: Arc<Dir>, port: u16) -> Router {
    Router::new()
        .fallback(content)
        .with_state(Shared { root, port })
}

enum Prepared {
    File {
        file: std::fs::File,
        size: u64,
        mime: String,
    },
    Listing(String),
    Redirect,
}

async fn content(
    State(shared): State<Shared>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let mut response = if method != Method::GET && method != Method::HEAD {
        let mut response = plain(StatusCode::METHOD_NOT_ALLOWED);
        response
            .headers_mut()
            .insert(header::ALLOW, "GET, HEAD".parse().unwrap());
        response
    } else if !valid_host(&headers, shared.port) {
        plain(StatusCode::FORBIDDEN)
    } else {
        prepare_response(shared, &uri, &headers, method == Method::HEAD).await
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    response
        .headers_mut()
        .insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    response
        .headers_mut()
        .insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    if method == Method::HEAD {
        *response.body_mut() = Body::empty();
    }
    response
}

fn valid_host(headers: &HeaderMap, port: u16) -> bool {
    let Some(authority) = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<axum::http::uri::Authority>().ok())
    else {
        return false;
    };
    authority.port_u16() == Some(port)
        && (authority.host().eq_ignore_ascii_case("localhost")
            || authority
                .host()
                .parse::<Ipv4Addr>()
                .is_ok_and(|ip| crate::network::allowed(IpAddr::V4(ip))))
}

async fn prepare_response(shared: Shared, uri: &Uri, headers: &HeaderMap, head: bool) -> Response {
    let parts = match parse_path(uri.path()) {
        Ok(parts) => parts,
        Err(status) => return plain(status),
    };
    let slash = uri.path().ends_with('/');
    let prepared = tokio::task::spawn_blocking(move || prepare(&shared.root, &parts, slash)).await;
    match prepared {
        Ok(Ok(Prepared::File { file, size, mime })) => {
            file_response(file, size, &mime, headers, head).await
        }
        Ok(Ok(Prepared::Listing(html))) => {
            let length = html.len();
            let body = if head {
                Body::empty()
            } else {
                Body::from(html)
            };
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
                .header(header::CONTENT_LENGTH, length)
                .body(body)
                .unwrap()
        }
        Ok(Ok(Prepared::Redirect)) => {
            // 多个开头斜线不能变成浏览器的跨来源重定向。
            let mut location = format!("/{}/", uri.path().trim_start_matches('/'));
            if let Some(query) = uri.query() {
                location.push('?');
                location.push_str(query);
            }
            match header::HeaderValue::from_str(&location) {
                Ok(location) => Response::builder()
                    .status(StatusCode::PERMANENT_REDIRECT)
                    .header(header::LOCATION, location)
                    .body(Body::empty())
                    .unwrap(),
                Err(_) => plain(StatusCode::BAD_REQUEST),
            }
        }
        Ok(Err(status)) => plain(status),
        Err(_) => plain(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

fn parse_path(path: &str) -> Result<Vec<String>, StatusCode> {
    let bytes = path.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'%'
            && (bytes
                .get(index + 1)
                .is_none_or(|byte| !byte.is_ascii_hexdigit())
                || bytes
                    .get(index + 2)
                    .is_none_or(|byte| !byte.is_ascii_hexdigit()))
        {
            return Err(StatusCode::BAD_REQUEST);
        }
    }
    let decoded = percent_decode_str(path)
        .decode_utf8()
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    if !decoded.starts_with('/') {
        return Err(StatusCode::BAD_REQUEST);
    }
    let mut parts = Vec::new();
    for part in decoded.split('/').filter(|part| !part.is_empty()) {
        if !valid_name(part) {
            return Err(StatusCode::NOT_FOUND);
        }
        parts.push(part.to_owned());
    }
    Ok(parts)
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.ends_with(['.', ' '])
        && !name.contains(['\\', ':'])
        && !name.chars().any(char::is_control)
        && !reserved_device_name(name)
        // Windows 的 8.3 别名可能指向点目录，不能仅按请求中是否带点判断。
        && !name.as_bytes().windows(2).any(|pair| pair[0] == b'~' && pair[1].is_ascii_digit())
}

fn reserved_device_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|suffix| {
                (suffix.len() == 1 && matches!(suffix.as_bytes()[0], b'1'..=b'9'))
                    || matches!(suffix, "¹" | "²" | "³")
            })
        })
}

fn read_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    options
}

fn prepare(root: &Dir, parts: &[String], slash: bool) -> Result<Prepared, StatusCode> {
    let mut directory = root.try_clone().map_err(|error| status(&error))?;
    if let Some((last, parents)) = parts.split_last() {
        for part in parents {
            directory = directory
                .open_dir_nofollow(part)
                .map_err(|error| status(&error))?;
        }
        let metadata = directory
            .symlink_metadata(last)
            .map_err(|error| status(&error))?;
        if metadata.is_dir() {
            directory = directory
                .open_dir_nofollow(last)
                .map_err(|error| status(&error))?;
        } else if metadata.is_file() {
            return open_file(&directory, last);
        } else {
            return Err(StatusCode::NOT_FOUND);
        }
    }
    if !slash {
        return Ok(Prepared::Redirect);
    }
    match open_file(&directory, "index.html") {
        Ok(index) => Ok(index),
        Err(StatusCode::NOT_FOUND) => listing(&directory, parts),
        Err(status) => Err(status),
    }
}

fn open_file(directory: &Dir, name: &str) -> Result<Prepared, StatusCode> {
    let file = directory
        .open_with(name, &read_options())
        .map_err(|error| status(&error))?;
    let metadata = file.metadata().map_err(|error| status(&error))?;
    if !metadata.is_file() {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(Prepared::File {
        file: file.into_std(),
        size: metadata.len(),
        mime: mime_guess::from_path(name)
            .first_or_octet_stream()
            .to_string(),
    })
}

fn listing(directory: &Dir, parts: &[String]) -> Result<Prepared, StatusCode> {
    let mut entries = Vec::new();
    for entry in directory.entries().map_err(|error| status(&error))? {
        let entry = entry.map_err(|error| status(&error))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !valid_name(&name) {
            continue;
        }
        let kind = entry.file_type().map_err(|error| status(&error))?;
        if kind.is_file() || kind.is_dir() {
            entries.push((!kind.is_dir(), name));
        }
    }
    entries.sort();
    let title = escape(parts.last().map_or("/", String::as_str));
    let mut html = format!(
        "<!doctype html><html lang=\"zh-CN\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>{title}</title><body><h1>{title}</h1><ul>"
    );
    if !parts.is_empty() {
        html.push_str("<li><a href=\"../\">../</a></li>");
    }
    for (file, name) in entries {
        let suffix = if file { "" } else { "/" };
        let href = utf8_percent_encode(&name, NON_ALPHANUMERIC);
        let _ = write!(
            html,
            "<li><a href=\"{href}{suffix}\">{}{suffix}</a></li>",
            escape(&name)
        );
    }
    html.push_str("</ul></body></html>");
    Ok(Prepared::Listing(html))
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn status(error: &io::Error) -> StatusCode {
    if error.kind() == io::ErrorKind::PermissionDenied {
        StatusCode::FORBIDDEN
    } else {
        StatusCode::NOT_FOUND
    }
}

fn plain(status: StatusCode) -> Response {
    (
        status,
        status.canonical_reason().unwrap_or("Request failed"),
    )
        .into_response()
}

fn range(headers: &HeaderMap, size: u64) -> Result<Option<(u64, u64)>, ()> {
    let Some(value) = headers.get(header::RANGE) else {
        return Ok(None);
    };
    let value = value
        .to_str()
        .map_err(|_| ())?
        .strip_prefix("bytes=")
        .ok_or(())?;
    let (start, end) = value.split_once('-').ok_or(())?;
    if size == 0 {
        return Err(());
    }
    let (start, end) = if start.is_empty() {
        let suffix = end.parse::<u64>().map_err(|_| ())?;
        if suffix == 0 {
            return Err(());
        }
        (size.saturating_sub(suffix), size - 1)
    } else {
        let start = start.parse::<u64>().map_err(|_| ())?;
        let end = if end.is_empty() {
            size - 1
        } else {
            end.parse::<u64>().map_err(|_| ())?.min(size - 1)
        };
        (start, end)
    };
    if start >= size || end < start {
        return Err(());
    }
    Ok(Some((start, end - start + 1)))
}

async fn file_response(
    file: std::fs::File,
    size: u64,
    mime: &str,
    headers: &HeaderMap,
    head: bool,
) -> Response {
    let Ok(selected) = range(headers, size) else {
        return Response::builder()
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::CONTENT_RANGE, format!("bytes */{size}"))
            .body(Body::empty())
            .unwrap();
    };
    let (offset, length) = selected.unwrap_or((0, size));
    let body = if head {
        Body::empty()
    } else {
        let mut file = tokio::fs::File::from_std(file);
        if offset != 0 && file.seek(std::io::SeekFrom::Start(offset)).await.is_err() {
            return plain(StatusCode::INTERNAL_SERVER_ERROR);
        }
        Body::from_stream(ReaderStream::new(file.take(length)))
    };
    let mut response = Response::builder()
        .status(if selected.is_some() {
            StatusCode::PARTIAL_CONTENT
        } else {
            StatusCode::OK
        })
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, length)
        .header(header::ACCEPT_RANGES, "bytes");
    if selected.is_some() {
        response = response.header(
            header::CONTENT_RANGE,
            format!("bytes {offset}-{}/{size}", offset + length - 1),
        );
    }
    response.body(body).unwrap()
}

#[cfg(test)]
mod tests {
    use super::valid_name;

    #[test]
    fn windows_aliases_and_superscript_device_names_are_not_public_names() {
        for name in ["GIT~1", "ENV~2.TXT", "COM¹.txt", "COM²", "LPT³.txt", "nul"] {
            assert!(!valid_name(name), "{name}");
        }
        for name in ["公司网站", "file~draft.html", "COMPUTER.txt", "a b.txt"] {
            assert!(valid_name(name), "{name}");
        }
    }
}
