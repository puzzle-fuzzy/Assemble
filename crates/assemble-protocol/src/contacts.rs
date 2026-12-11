//! 账户私有的轻量联系人；日程关联独立于标题与旧客户端的整份内容替换。

use serde::{Deserialize, Serialize};

pub const NAME_MAX_UNITS: usize = 120;
pub const MAX_PARTICIPANTS: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Contact {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactCreate {
    pub name: String,
}

impl ContactCreate {
    pub fn cleaned(&self) -> Option<Self> {
        if self
            .name
            .chars()
            .any(|c| c.is_control() && !c.is_whitespace())
        {
            return None;
        }
        let name = self.name.split_whitespace().collect::<Vec<_>>().join(" ");
        (!name.is_empty() && name.encode_utf16().count() <= NAME_MAX_UNITS).then_some(Self { name })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleParticipants {
    pub version: i64,
    pub contacts: Vec<Contact>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetScheduleParticipants {
    pub version: i64,
    pub contact_ids: Vec<String>,
}

impl SetScheduleParticipants {
    pub fn valid(&self) -> bool {
        self.version > 0
            && self.contact_ids.len() <= MAX_PARTICIPANTS
            && self.contact_ids.iter().all(|id| valid_contact_id(id))
    }
}

pub fn valid_contact_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id != "."
        && id != ".."
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_normalized_and_private_payloads_remain_bounded() {
        assert_eq!(
            ContactCreate {
                name: "  小王\t 同学  ".into()
            }
            .cleaned()
            .unwrap()
            .name,
            "小王 同学"
        );
        for name in [" ".to_owned(), "a\0b".into(), "😀".repeat(NAME_MAX_UNITS)] {
            assert!(ContactCreate { name }.cleaned().is_none());
        }
        assert!(
            SetScheduleParticipants {
                version: 1,
                contact_ids: vec![]
            }
            .valid()
        );
        assert!(
            !SetScheduleParticipants {
                version: 0,
                contact_ids: vec![]
            }
            .valid()
        );
    }
}
