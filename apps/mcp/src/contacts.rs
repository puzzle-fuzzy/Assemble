//! 本人联系人与日程参与人标签；不邀请其他账户，也不改变日程标题。

use assemble_client::ClientError;
use assemble_protocol::contacts::{ContactCreate, SetScheduleParticipants};
use rmcp::schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::tools::{self, Call, Failure};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Create {
    /// 联系人姓名，例如 Ting；只是当前账户的参与人标签，不是账户或设备身份。
    pub name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetParticipants {
    /// 日程标识；请先按 id 核对完整当前日程。
    pub id: String,
    /// `assemble_schedule_participants` 返回的最新版本。
    pub version: i64,
    /// 完整的目标联系人 id 列表；空数组明确移除全部参与人。
    pub contact_ids: Vec<String>,
}

fn encode(value: &impl Serialize) -> Result<String, Failure> {
    serde_json::to_string(value).map_err(|_| Failure::Other("联系人数据无法编码。".into()))
}

fn failure(error: &ClientError) -> Failure {
    if matches!(error, ClientError::Http { remote_code, .. } if remote_code.as_deref() == Some("VERSION_CONFLICT"))
    {
        return Failure::Rejected("日程版本已变化；请用 assemble_schedule_participants 重新读取最新 version 和完整 contacts，核对后再提交。本次没有自动重试写入。".into());
    }
    tools::explain(error)
}

pub async fn list(call: &Call<'_>) -> Result<String, Failure> {
    let contacts = call
        .client()
        .planner_contacts(&call.options())
        .await
        .map_err(|error| failure(&error))?;
    encode(&contacts)
}

pub async fn create(call: &Call<'_>, input: &Create) -> Result<String, Failure> {
    let input = ContactCreate {
        name: input.name.clone(),
    }
    .cleaned()
    .ok_or_else(|| Failure::Rejected("联系人姓名为空或不合规则，没有保存。".into()))?;
    let contact = call
        .client()
        .planner_contact_create(&input, &call.options())
        .await
        .map_err(|error| failure(&error))?;
    encode(&contact)
}

pub async fn participants(call: &Call<'_>, id: &str) -> Result<String, Failure> {
    let participants = call
        .client()
        .schedule_participants(id, &call.options())
        .await
        .map_err(|error| failure(&error))?;
    encode(&participants)
}

pub async fn set(call: &Call<'_>, input: &SetParticipants) -> Result<String, Failure> {
    let update = SetScheduleParticipants {
        version: input.version,
        contact_ids: input.contact_ids.clone(),
    };
    if !update.valid() {
        return Err(Failure::Rejected(
            "参与人内容不合规则；请提供最新正整数 version 和本人联系人 id 列表。".into(),
        ));
    }
    let participants = call
        .client()
        .set_schedule_participants(&input.id, &update, &call.options())
        .await
        .map_err(|error| failure(&error))?;
    encode(&participants)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn participant_inputs_require_explicit_versions_and_the_full_id_list() {
        for input in [
            json!({"id":"schedule","contactIds":[]}),
            json!({"id":"schedule","version":1}),
            json!({"id":"schedule","version":1,"contactIds":[],"title":"不属于此操作"}),
        ] {
            assert!(serde_json::from_value::<SetParticipants>(input).is_err());
        }
        let clear: SetParticipants =
            serde_json::from_value(json!({"id":"schedule","version":1,"contactIds":[]})).unwrap();
        assert!(clear.contact_ids.is_empty());
        assert!(
            serde_json::from_value::<Create>(json!({"name":"Ting","accountId":"other"})).is_err()
        );
    }

    #[test]
    fn conflicts_require_a_fresh_participant_read_without_automatic_write_retry() {
        let result = failure(&ClientError::Http {
            status: 409,
            remote_code: Some("VERSION_CONFLICT".into()),
        });
        let message = result.message();
        assert!(message.contains("assemble_schedule_participants"));
        assert!(message.contains("没有自动重试"));
        assert!(matches!(
            failure(&ClientError::Http {
                status: 401,
                remote_code: None
            }),
            Failure::LoggedOut
        ));
    }
}
