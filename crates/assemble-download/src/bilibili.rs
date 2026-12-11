//! 匿名解析公开视频与指定分 P，只使用平台提供的完整 MP4，不读取浏览器会话。

use assemble_protocol::downloads::DownloadVariant;
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::network::{Network, headers, source_url};
use crate::{DownloadError, MAX_METADATA, Result};

const REFERER: &str = "https://www.bilibili.com/";

fn video_host(url: &Url) -> bool {
    matches!(
        url.host_str(),
        Some("bilibili.com" | "www.bilibili.com" | "m.bilibili.com")
    )
}

fn short_host(url: &Url) -> bool {
    url.host_str() == Some("b23.tv")
}

fn shared_url(value: &str) -> Result<Url> {
    if value.len() > 16_384 {
        return Err(DownloadError::InvalidSource);
    }
    let mut found = Vec::new();
    for (index, _) in value.match_indices("http") {
        let tail = &value[index..];
        let end = tail
            .find(|c: char| {
                c.is_whitespace()
                    || matches!(
                        c,
                        '"' | '\'' | '<' | '>' | '，' | '。' | '）' | ')' | '」' | '】'
                    )
            })
            .unwrap_or(tail.len());
        if let Ok(url) = source_url(&tail[..end])
            && (video_host(&url) || short_host(&url))
            && url.port().is_none()
            && !found.contains(&url)
        {
            found.push(url);
        }
    }
    if found.len() != 1 {
        return Err(DownloadError::InvalidSource);
    }
    found.pop().ok_or(DownloadError::InvalidSource)
}

struct Identity {
    parameter: &'static str,
    value: String,
    page: u64,
}

fn bvid(value: &str) -> bool {
    value.len() == 12 && value.starts_with("BV") && value.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn identity(url: &Url) -> Result<Identity> {
    if !video_host(url) || url.port().is_some() {
        return Err(DownloadError::InvalidSource);
    }
    let parts: Vec<_> = url.path().trim_matches('/').split('/').collect();
    let ["video", id] = parts.as_slice() else {
        return Err(DownloadError::Unsupported);
    };
    let (parameter, value) = if bvid(id) {
        ("bvid", (*id).to_owned())
    } else if let Some(aid) = id.strip_prefix("av")
        && !aid.is_empty()
        && aid.bytes().all(|b| b.is_ascii_digit())
        && aid.parse::<u64>().is_ok_and(|v| v > 0)
    {
        ("aid", aid.to_owned())
    } else {
        return Err(DownloadError::InvalidSource);
    };
    let pages: Vec<_> = url.query_pairs().filter(|(key, _)| key == "p").collect();
    let page = match pages.as_slice() {
        [] => 1,
        [(_, value)] => value
            .parse::<u64>()
            .ok()
            .filter(|v| *v > 0)
            .ok_or(DownloadError::InvalidSource)?,
        _ => return Err(DownloadError::InvalidSource),
    };
    Ok(Identity {
        parameter,
        value,
        page,
    })
}

struct Video {
    bvid: String,
    cid: u64,
    title: String,
    duration: u64,
}

fn video(data: &Value, id: &Identity) -> Result<Video> {
    let actual = data
        .get("bvid")
        .and_then(Value::as_str)
        .filter(|v| bvid(v))
        .ok_or(DownloadError::SourceUnavailable)?;
    let matches = if id.parameter == "bvid" {
        actual == id.value
    } else {
        data.get("aid")
            .and_then(Value::as_u64)
            .map(|v| v.to_string())
            .as_deref()
            == Some(id.value.as_str())
    };
    if !matches || data.get("state").and_then(Value::as_i64) != Some(0) {
        return Err(DownloadError::SourceUnavailable);
    }
    let rights = data.get("rights").ok_or(DownloadError::SourceUnavailable)?;
    if ["pay", "ugc_pay", "is_stein_gate"].iter().any(|key| {
        rights
            .get(key)
            .and_then(Value::as_u64)
            .is_some_and(|v| v != 0)
    }) || data.get("is_upower_exclusive").and_then(Value::as_bool) == Some(true)
        || data
            .get("redirect_url")
            .and_then(Value::as_str)
            .is_some_and(|v| !v.is_empty())
    {
        return Err(DownloadError::Unsupported);
    }
    let pages = data
        .get("pages")
        .and_then(Value::as_array)
        .ok_or(DownloadError::SourceUnavailable)?;
    let page = pages
        .iter()
        .find(|v| v.get("page").and_then(Value::as_u64) == Some(id.page))
        .ok_or(DownloadError::InvalidSource)?;
    let cid = page
        .get("cid")
        .and_then(Value::as_u64)
        .filter(|v| *v > 0)
        .ok_or(DownloadError::SourceUnavailable)?;
    let duration = page
        .get("duration")
        .and_then(Value::as_u64)
        .filter(|v| *v > 0)
        .ok_or(DownloadError::SourceUnavailable)?;
    let title = data
        .get("title")
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty())
        .ok_or(DownloadError::SourceUnavailable)?;
    let title = if pages.len() > 1 {
        format!(
            "{title} P{} {}",
            id.page,
            page.get("part").and_then(Value::as_str).unwrap_or_default()
        )
    } else {
        title.to_owned()
    };
    Ok(Video {
        bvid: actual.to_owned(),
        cid,
        title,
        duration,
    })
}

pub(crate) struct Resolved {
    pub title: String,
    pub url: Url,
    pub variant: DownloadVariant,
    pub duration: f64,
}

fn stream(data: &Value, video: Video) -> Result<Resolved> {
    if data.get("is_preview").and_then(Value::as_bool) == Some(true)
        || !matches!(
            data.get("format").and_then(Value::as_str),
            Some("mp4" | "hdmp4")
        )
    {
        return Err(DownloadError::Unsupported);
    }
    let duration = data
        .get("timelength")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0)
        .ok_or(DownloadError::SourceUnavailable)?
        / 1000.0;
    // 试看片段不能冒充完整视频；旧 FLV 多段也不能只保存第一段。
    #[allow(clippy::cast_precision_loss)]
    if duration + 2.0 < video.duration as f64 {
        return Err(DownloadError::Unsupported);
    }
    let parts = data
        .get("durl")
        .and_then(Value::as_array)
        .ok_or(DownloadError::SourceUnavailable)?;
    let [part] = parts.as_slice() else {
        return Err(DownloadError::Unsupported);
    };
    let url = source_url(
        part.get("url")
            .and_then(Value::as_str)
            .ok_or(DownloadError::SourceUnavailable)?,
    )?;
    let height = match data.get("quality").and_then(Value::as_u64) {
        Some(16) => 360,
        Some(32) => 480,
        Some(64) => 720,
        Some(80) => 1080,
        _ => return Err(DownloadError::Unsupported),
    };
    Ok(Resolved {
        title: video.title,
        url,
        variant: DownloadVariant {
            id: "v0".into(),
            width: None,
            height: Some(height),
            bandwidth: None,
        },
        duration,
    })
}

async fn api(network: &Network, url: &Url, cancel: &CancellationToken) -> Result<Value> {
    let (final_url, body) = network
        .bytes(url, &headers(Some(REFERER))?, MAX_METADATA, cancel)
        .await?;
    if final_url.origin() != url.origin() {
        return Err(DownloadError::InvalidSource);
    }
    let value: Value =
        serde_json::from_slice(&body).map_err(|_| DownloadError::SourceUnavailable)?;
    if value.get("code").and_then(Value::as_i64) != Some(0) {
        return Err(DownloadError::SourceUnavailable);
    }
    value
        .get("data")
        .cloned()
        .ok_or(DownloadError::SourceUnavailable)
}

async fn resolve_video(
    id: Identity,
    base: &Url,
    network: &Network,
    cancel: &CancellationToken,
) -> Result<Resolved> {
    let mut url = base
        .join("/x/web-interface/view")
        .map_err(|_| DownloadError::InvalidSource)?;
    url.query_pairs_mut().append_pair(id.parameter, &id.value);
    let video = video(&api(network, &url, cancel).await?, &id)?;
    let mut url = base
        .join("/x/player/playurl")
        .map_err(|_| DownloadError::InvalidSource)?;
    url.query_pairs_mut()
        .append_pair("bvid", &video.bvid)
        .append_pair("cid", &video.cid.to_string())
        .append_pair("qn", "64")
        .append_pair("fnval", "1")
        .append_pair("platform", "html5")
        .append_pair("high_quality", "1");
    stream(&api(network, &url, cancel).await?, video)
}

pub(crate) async fn resolve(
    value: &str,
    network: &Network,
    cancel: &CancellationToken,
) -> Result<Resolved> {
    let mut url = shared_url(value)?;
    if short_host(&url) {
        (url, _) = network
            .fetch(&url, &headers(Some(REFERER))?, None, None, cancel)
            .await?;
    }
    resolve_video(
        identity(&url)?,
        &source_url("https://api.bilibili.com/")?,
        network,
        cancel,
    )
    .await
}

#[cfg(test)]
mod tests;
