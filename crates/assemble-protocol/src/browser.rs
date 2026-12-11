//! 浏览器只请求具名下载或保存选中文本；本机桥接凭据不属于此协议，也不会返回扩展。
use crate::downloads::DownloadInput;
use crate::memo::{MemoContent, MemoCreate, TITLE_MAX_UNITS};
use serde::{Deserialize, Serialize};

pub const BROWSER_VERSION: u8 = 1;
pub const BROWSER_MESSAGE_BYTES: usize = 65_536;
pub const BROWSER_MEMO_BYTES: usize = 512 * 1024;

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserDownload {
    pub request_id: String,
    pub input: DownloadInput,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<crate::downloads::DownloadInitiator>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserMemo {
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub body: String,
}

impl BrowserMemo {
    pub fn into_memo(self) -> Option<MemoCreate> {
        let title = self.title.unwrap_or_else(|| {
            let mut units = TITLE_MAX_UNITS;
            self.body
                .trim()
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .filter(|character| !character.is_control())
                .map_while(|character| {
                    units = units.checked_sub(character.len_utf16())?;
                    Some(character)
                })
                .collect()
        });
        let request = MemoCreate {
            request_id: self.request_id,
            content: MemoContent {
                title,
                text: self.body,
            },
        };
        request.valid().then_some(request)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum BrowserMessage {
    Hello,
    Download {
        #[serde(rename = "requestId")]
        request_id: String,
        input: DownloadInput,
    },
    SaveMemo {
        input: BrowserMemo,
    },
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserReply {
    pub version: u8,
    pub ok: bool,
    pub task_id: Option<String>,
    pub error_code: Option<String>,
}

impl BrowserReply {
    pub fn success(task_id: Option<String>) -> Self {
        Self {
            version: BROWSER_VERSION,
            ok: true,
            task_id,
            error_code: None,
        }
    }
    pub fn failure(code: &str) -> Self {
        Self {
            version: BROWSER_VERSION,
            ok: false,
            task_id: None,
            error_code: Some(code.to_owned()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_messages_share_the_extension_contract_and_reject_credentials() {
        let samples: serde_json::Value = serde_json::from_str(include_str!(
            "../../../apps/browser-extension/contract/messages.json"
        ))
        .unwrap();
        for sample in samples["requests"].as_array().unwrap() {
            let request: BrowserMessage = serde_json::from_value(sample.clone()).unwrap();
            assert_eq!(serde_json::to_value(request).unwrap(), *sample);
        }
        for sample in samples["replies"].as_array().unwrap() {
            let reply: BrowserReply = serde_json::from_value(sample.clone()).unwrap();
            assert_eq!(serde_json::to_value(reply).unwrap(), *sample);
        }
        let mut value = samples["requests"][1].clone();
        value["input"]["cookie"] = serde_json::json!("forbidden");
        assert!(serde_json::from_value::<BrowserMessage>(value).is_err());
        let mut value = samples["requests"][2].clone();
        value["input"]["token"] = serde_json::json!("forbidden");
        assert!(serde_json::from_value::<BrowserMessage>(value).is_err());
    }

    #[test]
    fn a_missing_title_uses_the_first_selected_line_and_preserves_text() {
        let body = format!(" \r\n{}\trest\r\n第二行 \n", "😀".repeat(101));
        let request = BrowserMemo {
            request_id: "selection-1".into(),
            title: None,
            body: body.clone(),
        }
        .into_memo()
        .unwrap();
        assert_eq!(request.content.title, "😀".repeat(100));
        assert_eq!(request.content.text, body);
    }
}
