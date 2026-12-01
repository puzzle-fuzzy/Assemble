//! 账户私有的文字整理工具；模型结果只能提出建议，采纳需要用户明确授权。

use assemble_client::ClientError;
use assemble_protocol::{life, primitives::Timestamp};
use rmcp::schemars::JsonSchema;
use serde::Deserialize;

use crate::tools::{Call, Failure, explain};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Id {
    pub id: String,
}
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Versioned {
    pub id: String,
    pub version: i64,
}
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    pub request_id: String,
    /// 默认领取到期每日作业；用户明确要求立即整理才设为 true，不占每日槽。
    #[serde(default)]
    pub manual: bool,
    /// 仅手动整理可指定今天或过去的北京时间日期。
    pub slot_date: Option<String>,
}
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CaptureCreate {
    pub request_id: String,
    pub text: String,
    #[schemars(with = "String")]
    pub recorded_at: Timestamp,
    #[schemars(with = "Option<String>")]
    pub occurred_at: Option<Timestamp>,
    /// 当前阶段固定 Asia/Shanghai，不根据运行机器推断。
    pub timezone: String,
}
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CaptureUpdate {
    pub id: String,
    pub version: i64,
    pub text: String,
    #[schemars(with = "Option<String>")]
    pub occurred_at: Option<Timestamp>,
}
fn page_size() -> u16 {
    100
}
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Captures {
    #[serde(default)]
    pub after: i64,
    pub through: Option<i64>,
    #[serde(default = "page_size")]
    pub page_size: u16,
}
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Lease {
    pub id: String,
    pub fence: i64,
}
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Inputs {
    pub id: String,
    pub fence: i64,
    #[serde(default)]
    pub after: i64,
    #[serde(default = "page_size")]
    pub page_size: u16,
}
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Submit {
    pub id: String,
    pub request_id: String,
    pub fence: i64,
    #[schemars(with = "schema::Result")]
    pub result: life::ReviewResult,
}
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveSelected {
    pub request_id: String,
    /// 用户明确指定的北京时间归档日期，格式 YYYY-MM-DD；不得据补做当天重解释原文日期。
    pub slot_date: String,
    /// 1 至 100 条不重复的本人采集标识与读取到的真实版本。
    #[schemars(with = "Vec<schema::SourceVersion>")]
    pub sources: Vec<life::ReviewSourceVersion>,
    /// facts 非空，suggestions 必须 []，questions 不需要时传 []。
    #[schemars(with = "schema::Result")]
    pub result: life::ReviewResult,
}
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum FailureCode {
    ExternalUnavailable,
    InvalidResult,
    Cancelled,
}
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Fail {
    pub id: String,
    pub fence: i64,
    pub error_code: FailureCode,
}
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskCreate {
    pub request_id: String,
    pub title: String,
    pub notes: Option<String>,
    pub planned_date: Option<String>,
    #[schemars(with = "Option<String>")]
    pub due_at: Option<Timestamp>,
}
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TaskStatus {
    Open,
    Done,
}
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskUpdate {
    pub id: String,
    pub version: i64,
    pub status: TaskStatus,
    pub title: String,
    pub notes: Option<String>,
    pub planned_date: Option<String>,
    #[schemars(with = "Option<String>")]
    pub due_at: Option<Timestamp>,
}
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Proposal {
    pub id: String,
    pub version: i64,
    pub request_id: String,
}

// 协议不依赖 MCP；这些类型只描述同一份协议结果的工具输入 schema。
#[allow(dead_code)]
mod schema {
    use super::JsonSchema;
    #[derive(JsonSchema)]
    pub struct SourceVersion {
        pub id: String,
        pub version: i64,
    }
    #[derive(JsonSchema)]
    #[serde(rename_all = "camelCase")]
    pub struct Result {
        pub facts: Vec<Finding>,
        pub suggestions: Vec<Suggestion>,
        pub questions: Vec<String>,
    }
    #[derive(JsonSchema)]
    #[serde(rename_all = "camelCase")]
    pub struct Finding {
        pub text: String,
        pub source_ids: Vec<String>,
    }
    #[derive(JsonSchema)]
    #[serde(rename_all = "camelCase")]
    pub struct Suggestion {
        pub action_id: String,
        pub source_ids: Vec<String>,
        pub action: Action,
    }
    #[derive(JsonSchema)]
    #[serde(tag = "kind", content = "content", rename_all = "camelCase")]
    pub enum Action {
        Task(Task),
        Reminder(Reminder),
        Schedule(Schedule),
    }
    #[derive(JsonSchema)]
    #[serde(rename_all = "camelCase")]
    pub struct Task {
        pub title: String,
        pub notes: Option<String>,
        pub planned_date: Option<String>,
        pub due_at: Option<String>,
    }
    #[derive(JsonSchema)]
    #[serde(rename_all = "camelCase")]
    pub struct Reminder {
        pub title: String,
        pub due_at: String,
        pub notes: Option<String>,
    }
    #[derive(JsonSchema)]
    #[serde(rename_all = "camelCase")]
    pub struct Schedule {
        pub title: String,
        pub location: Option<Location>,
        pub start_at: String,
        pub end_at: Option<String>,
        #[serde(default)]
        pub repeat: crate::tools::RepeatInput,
        pub repeat_until: Option<String>,
        pub remind_before: Option<u32>,
        pub notes: Option<String>,
    }
    #[derive(JsonSchema)]
    pub struct Location {
        pub label: String,
        pub address: String,
    }
}

fn failure(error: &ClientError) -> Failure {
    match error {
        ClientError::Http { remote_code, .. }
            if remote_code.as_deref() == Some("LIFE_CURSOR_STALE") =>
        {
            Failure::Rejected(
                "采集批次期间原文已变化；丢弃本批并从 after=0、无 through 重新读取。".into(),
            )
        }
        ClientError::Http { remote_code, .. }
            if matches!(
                remote_code.as_deref(),
                Some(
                    "LIFE_LEASE_LOST"
                        | "LIFE_LEASE_EXPIRED"
                        | "LIFE_LEASE_STALE"
                        | "LIFE_FENCE_STALE"
                )
            ) =>
        {
            Failure::Rejected(
                "整理租约已过期或被新尝试接管；停止提交，重新读取作业状态，不能沿用旧 fence。"
                    .into(),
            )
        }
        ClientError::Http { status: 409, .. } => Failure::Rejected(
            "生活记录的版本、来源或请求标识已变化；先按 id 读取最新记录，不自动覆盖或换键重试。"
                .into(),
        ),
        _ => explain(error),
    }
}
fn encode(value: &impl serde::Serialize) -> Result<String, Failure> {
    serde_json::to_string(value).map_err(|_| Failure::Other("生活记录结果无法编码。".into()))
}
fn version(value: i64) -> Result<(), Failure> {
    if value > 0 {
        Ok(())
    } else {
        Err(Failure::Rejected(
            "必须使用读取结果中的正整数版本或 fence。".into(),
        ))
    }
}
fn request(value: &str) -> Result<(), Failure> {
    if life::valid_request_id(value) {
        Ok(())
    } else {
        Err(Failure::Rejected(
            "requestId 必须是有效稳定标识；同一请求重试保持标识与内容不变。".into(),
        ))
    }
}
fn page(after: i64, size: u16) -> Result<(), Failure> {
    if after >= 0 && (1..=100).contains(&size) {
        Ok(())
    } else {
        Err(Failure::Rejected(
            "after 不可为负，pageSize 必须在 1 至 100 之间。".into(),
        ))
    }
}

pub async fn capture_create(call: &Call<'_>, input: &CaptureCreate) -> Result<String, Failure> {
    request(&input.request_id)?;
    let value = call
        .client()
        .life_capture_create(
            &life::CaptureCreate {
                request_id: input.request_id.clone(),
                text: input.text.clone(),
                recorded_at: input.recorded_at,
                occurred_at: input.occurred_at,
                timezone: input.timezone.clone(),
            },
            &call.options(),
        )
        .await
        .map_err(|error| failure(&error))?;
    encode(&value)
}
pub async fn capture_list(call: &Call<'_>, input: &Captures) -> Result<String, Failure> {
    page(input.after, input.page_size)?;
    let value = call
        .client()
        .life_capture_list(
            &life::CaptureQuery {
                after: input.after,
                through: input.through,
                page_size: input.page_size,
            },
            &call.options(),
        )
        .await
        .map_err(|error| failure(&error))?;
    encode(&value)
}
pub async fn capture_get(call: &Call<'_>, input: &Id) -> Result<String, Failure> {
    let value = call
        .client()
        .life_capture_get(&input.id, &call.options())
        .await
        .map_err(|error| failure(&error))?;
    encode(&value)
}
pub async fn capture_update(call: &Call<'_>, input: &CaptureUpdate) -> Result<String, Failure> {
    version(input.version)?;
    let value = call
        .client()
        .life_capture_update(
            &input.id,
            &life::CaptureUpdate {
                version: input.version,
                text: input.text.clone(),
                occurred_at: input.occurred_at,
            },
            &call.options(),
        )
        .await
        .map_err(|error| failure(&error))?;
    encode(&value)
}
pub async fn capture_remove(call: &Call<'_>, input: &Versioned) -> Result<String, Failure> {
    version(input.version)?;
    let value = call
        .client()
        .life_capture_remove(&input.id, input.version, &call.options())
        .await
        .map_err(|error| failure(&error))?;
    encode(&value)
}
pub async fn review_list(call: &Call<'_>) -> Result<String, Failure> {
    let value = call
        .client()
        .life_review_list(&call.options())
        .await
        .map_err(|error| failure(&error))?;
    encode(&value)
}
pub async fn review_get(call: &Call<'_>, input: &Id) -> Result<String, Failure> {
    let value = call
        .client()
        .life_review_get(&input.id, &call.options())
        .await
        .map_err(|error| failure(&error))?;
    encode(&value)
}
pub async fn review_claim(call: &Call<'_>, input: &Request) -> Result<String, Failure> {
    request(&input.request_id)?;
    let value = call
        .client()
        .life_review_claim(
            &life::ReviewClaimInput {
                request_id: input.request_id.clone(),
                manual: input.manual,
                slot_date: input.slot_date.clone(),
            },
            &call.options(),
        )
        .await
        .map_err(|error| failure(&error))?;
    encode(&value)
}
pub async fn review_heartbeat(call: &Call<'_>, input: &Lease) -> Result<String, Failure> {
    version(input.fence)?;
    let value = call
        .client()
        .life_review_heartbeat(
            &input.id,
            &life::LeaseInput { fence: input.fence },
            &call.options(),
        )
        .await
        .map_err(|error| failure(&error))?;
    encode(&value)
}
pub async fn review_inputs(call: &Call<'_>, input: &Inputs) -> Result<String, Failure> {
    version(input.fence)?;
    page(input.after, input.page_size)?;
    let value = call
        .client()
        .life_review_inputs(
            &input.id,
            &life::ReviewInputQuery {
                fence: input.fence,
                after: input.after,
                page_size: input.page_size,
            },
            &call.options(),
        )
        .await
        .map_err(|error| failure(&error))?;
    encode(&value)
}
pub async fn review_submit(call: &Call<'_>, input: &Submit) -> Result<String, Failure> {
    version(input.fence)?;
    request(&input.request_id)?;
    if !life::valid_result(&input.result) {
        return Err(Failure::Rejected(
            "整理结果不合契约；事实与提案必须附冻结输入中的 sourceIds，动作标识不可重复。".into(),
        ));
    }
    let value = call
        .client()
        .life_review_submit(
            &input.id,
            &life::ReviewSubmit {
                request_id: input.request_id.clone(),
                fence: input.fence,
                result: input.result.clone(),
            },
            &call.options(),
        )
        .await
        .map_err(|error| failure(&error))?;
    encode(&value)
}
pub async fn review_save_selected(
    call: &Call<'_>,
    input: &SaveSelected,
) -> Result<String, Failure> {
    let input = life::ReviewSaveSelected {
        request_id: input.request_id.clone(),
        slot_date: input.slot_date.clone(),
        sources: input.sources.clone(),
        result: input.result.clone(),
    };
    if !life::valid_selected_review(&input) {
        return Err(Failure::Rejected("按日补记必须带合法 requestId、归档日期及 1 至 100 条唯一来源和真实版本；facts 不可为空，suggestions 必须 []，questions 不需要时传 []。".into()));
    }
    let value = call
        .client()
        .life_review_save_selected(&input, &call.options())
        .await
        .map_err(|error| failure(&error))?;
    encode(&value)
}
pub async fn review_fail(call: &Call<'_>, input: &Fail) -> Result<String, Failure> {
    version(input.fence)?;
    let code = match input.error_code {
        FailureCode::ExternalUnavailable => life::ReviewFailureCode::ExternalUnavailable,
        FailureCode::InvalidResult => life::ReviewFailureCode::InvalidResult,
        FailureCode::Cancelled => life::ReviewFailureCode::Cancelled,
    };
    let value = call
        .client()
        .life_review_fail(
            &input.id,
            &life::ReviewFail {
                fence: input.fence,
                error_code: code,
            },
            &call.options(),
        )
        .await
        .map_err(|error| failure(&error))?;
    encode(&value)
}
pub async fn review_retry(call: &Call<'_>, input: &Versioned) -> Result<String, Failure> {
    version(input.version)?;
    let value = call
        .client()
        .life_review_retry(&input.id, input.version, &call.options())
        .await
        .map_err(|error| failure(&error))?;
    encode(&value)
}
pub async fn task_list(call: &Call<'_>) -> Result<String, Failure> {
    let value = call
        .client()
        .life_task_list(&call.options())
        .await
        .map_err(|error| failure(&error))?;
    encode(&value)
}
pub async fn task_create(call: &Call<'_>, input: &TaskCreate) -> Result<String, Failure> {
    request(&input.request_id)?;
    let value = call
        .client()
        .life_task_create(
            &life::TaskCreate {
                request_id: input.request_id.clone(),
                content: life::TaskContent {
                    title: input.title.clone(),
                    notes: input.notes.clone(),
                    planned_date: input.planned_date.clone(),
                    due_at: input.due_at,
                },
            },
            &call.options(),
        )
        .await
        .map_err(|error| failure(&error))?;
    encode(&value)
}
pub async fn task_update(call: &Call<'_>, input: &TaskUpdate) -> Result<String, Failure> {
    version(input.version)?;
    let value = call
        .client()
        .life_task_update(
            &input.id,
            &life::TaskUpdate {
                version: input.version,
                status: match input.status {
                    TaskStatus::Open => life::TaskStatus::Open,
                    TaskStatus::Done => life::TaskStatus::Done,
                },
                content: life::TaskContent {
                    title: input.title.clone(),
                    notes: input.notes.clone(),
                    planned_date: input.planned_date.clone(),
                    due_at: input.due_at,
                },
            },
            &call.options(),
        )
        .await
        .map_err(|error| failure(&error))?;
    encode(&value)
}
pub async fn task_remove(call: &Call<'_>, input: &Versioned) -> Result<String, Failure> {
    version(input.version)?;
    call.client()
        .life_task_remove(&input.id, input.version, &call.options())
        .await
        .map_err(|error| failure(&error))?;
    Ok("任务已删除。".into())
}
pub async fn proposal_apply(call: &Call<'_>, input: &Proposal) -> Result<String, Failure> {
    version(input.version)?;
    request(&input.request_id)?;
    let value = call
        .client()
        .life_proposal_apply(
            &input.id,
            &life::ProposalApply {
                request_id: input.request_id.clone(),
                version: input.version,
            },
            &call.options(),
        )
        .await
        .map_err(|error| failure(&error))?;
    encode(&value)
}
pub async fn proposal_dismiss(call: &Call<'_>, input: &Proposal) -> Result<String, Failure> {
    version(input.version)?;
    request(&input.request_id)?;
    let value = call
        .client()
        .life_proposal_dismiss(
            &input.id,
            &life::ProposalApply {
                request_id: input.request_id.clone(),
                version: input.version,
            },
            &call.options(),
        )
        .await
        .map_err(|error| failure(&error))?;
    encode(&value)
}
