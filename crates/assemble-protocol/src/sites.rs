//! 静态发布管理接口。文件正文使用原始 ZIP，只有登记的版本才有访问入口。
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Site {
    pub id: String,
    pub slug: String,
    pub revision: u64,
    pub live_version_id: Option<String>,
    pub live_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    pub id: String,
    pub created_at: crate::primitives::Timestamp,
    pub size: u64,
    pub file_count: u32,
    pub spa: bool,
    pub preview_url: String,
    pub was_published: bool,
    #[serde(default)]
    pub inspection: Inspection,
}

/// 检查是提示而非发布授权。浏览器运行时生成的链接仍应通过预览核对。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Inspection {
    pub root_relative: u32,
    pub missing: u32,
    pub service_worker: bool,
    pub skipped: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Listing {
    pub configured: bool,
    pub sites: Vec<Site>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct History {
    pub versions: Vec<Version>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Create {
    pub slug: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Publish {
    pub revision: u64,
    pub version_id: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Unpublish {
    pub revision: u64,
}

/// 助手可核对已登记版本并请求切换，预览地址保留在管理端。
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionSummary {
    pub id: String,
    pub created_at: crate::primitives::Timestamp,
    pub size: u64,
    pub file_count: u32,
    pub spa: bool,
    pub was_published: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct VersionHistory {
    pub versions: Vec<VersionSummary>,
}

pub fn valid_id(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
