//! 匿名网页下载；来源只提交给服务器，响应不包含 Cookie、来源 URL 或存储路径。
use serde::{Deserialize, Serialize};

use crate::downloads::{DownloadFile, DownloadTask};
use crate::primitives::Timestamp;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub download: DownloadTask,
    pub files: Vec<DownloadFile>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub expires_at: Timestamp,
    pub tools_available: bool,
    pub tasks: Vec<Task>,
}

#[derive(PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Start {
    pub request_id: String,
    pub preview_id: String,
    pub variant_id: String,
    #[serde(default)]
    pub file_ids: Vec<u32>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Started {
    pub id: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn web_download_samples_round_trip_without_credentials_sources_or_paths() {
        let samples: serde_json::Value =
            serde_json::from_str(include_str!("../fixtures/web-downloads.json")).unwrap();
        let view: View = serde_json::from_value(samples["view"].clone()).unwrap();
        let preview: crate::downloads::DownloadPreview =
            serde_json::from_value(samples["preview"].clone()).unwrap();
        assert_eq!(serde_json::to_value(view).unwrap(), samples["view"]);
        assert_eq!(serde_json::to_value(preview).unwrap(), samples["preview"]);
    }
}
