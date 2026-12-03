//! 同一账户设备间的共享纯文本；版本用于条件写入，原文不作解释或清理。
use serde::{Deserialize, Serialize};

pub const MAX_TEXT_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SharedText {
    pub text: String,
    pub version: i64,
}

impl SharedText {
    pub fn valid(&self) -> bool {
        self.version >= 0 && self.text.len() <= MAX_TEXT_BYTES
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_bounded_by_utf8_bytes_and_keeps_blank_and_unicode_verbatim() {
        for text in ["", " \t\r\n ", "<script>只是一段原文</script>🙂\0"] {
            let value = SharedText {
                text: text.into(),
                version: 0,
            };
            assert!(value.valid());
            assert_eq!(
                serde_json::from_str::<SharedText>(&serde_json::to_string(&value).unwrap())
                    .unwrap(),
                value
            );
        }
        let mut value = SharedText {
            text: "🙂".repeat(MAX_TEXT_BYTES / 4),
            version: i64::MAX,
        };
        assert!(value.valid());
        value.text.push('a');
        assert!(!value.valid());
        value.text.clear();
        value.version = -1;
        assert!(!value.valid());
        assert!(
            serde_json::from_str::<SharedText>(r#"{"text":"","version":0,"accountId":"other"}"#)
                .is_err()
        );
    }
}
