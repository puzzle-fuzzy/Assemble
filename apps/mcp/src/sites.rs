//! 助手只操作已经登记的站点版本，预览地址和网站文件始终由管理端处理。
use assemble_client::ClientError;
use assemble_protocol::sites;
use rmcp::schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::tools::{self, Call, Failure};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct History {
    pub site_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Publish {
    pub site_id: String,
    pub version_id: String,
    pub revision: u64,
}

fn explain(error: &ClientError) -> Failure {
    let ClientError::Http {
        status,
        remote_code,
    } = error
    else {
        return tools::explain(error);
    };
    let reason = match (*status, remote_code.as_deref()) {
        (403, _) => "这台助手设备没有站点发布授权。请使用已授权的设备或在网页管理端操作。",
        (503, Some("SITE_DISABLED")) => "服务端尚未启用静态站点发布。",
        (_, Some("VERSION_CONFLICT")) => {
            "站点的正式版本已变化。请用 assemble_sites_list 核对当前正式版本和最新 revision，再决定是否切换。"
        }
        (404, _) => "找不到这个站点或版本。请重新查询当前站点和版本列表。",
        _ => return tools::explain(error),
    };
    Failure::Rejected(reason.into())
}

fn json(value: &impl Serialize) -> Result<String, Failure> {
    serde_json::to_string(value).map_err(|_| Failure::Other("站点数据无法读取。".into()))
}

pub async fn list(call: &Call<'_>) -> Result<String, Failure> {
    let listing = call
        .client()
        .sites(&call.options())
        .await
        .map_err(|error| explain(&error))?;
    json(&listing)
}

pub async fn history(call: &Call<'_>, input: &History) -> Result<String, Failure> {
    let history = call
        .client()
        .site_versions(&input.site_id, &call.options())
        .await
        .map_err(|error| explain(&error))?;
    json(&history)
}

pub async fn publish(call: &Call<'_>, input: &Publish) -> Result<String, Failure> {
    let site = call
        .client()
        .site_publish(
            &input.site_id,
            &sites::Publish {
                version_id: input.version_id.clone(),
                revision: input.revision,
            },
            &call.options(),
        )
        .await
        .map_err(|error| explain(&error))?;
    json(&site)
}
