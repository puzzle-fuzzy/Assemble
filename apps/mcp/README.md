# Assemble MCP

`assemble-mcp` 把当前账户的业务能力接到 Codex、ZCode 等 MCP 客户端。它使用标准输入输出提供 61 个具名工具，没有通用 HTTP、SQL、文件路径或剪贴板工具。规则与接口沿用 `assemble-protocol` 和 `assemble-client`。

## 接入

运行 `assemble-mcp login --name "Codex"`，由用户在系统浏览器完成登录；`assemble-mcp status` 查看当前连接和设备身份。运行 `assemble-mcp print-config codex` 或 `assemble-mcp print-config zcode` 生成客户端配置，再以 `assemble-mcp serve` 启动。省略子命令也会提供 stdio 服务。

配置只包含可执行文件和参数，令牌留在本机系统钥匙串。退出使用 `assemble-mcp logout`；服务端未确认撤销时保留本机登录。设备名称是可变标签，不能证明调用者是某个模型。新增工具以当前二进制的 `tools/list` 和输入 schema 为准；旧服务端不支持接口时明确失败，不改走其他写入方式。

## 工具清单

### 日程、参与人、提醒与通知（18 个）

| 工具                                 | 用途                                                   |
| ------------------------------------ | ------------------------------------------------------ |
| `assemble_planner`                   | 近期工作名单、当前时间和未读通知；不是完整历史         |
| `assemble_planner_query`             | 指定时间窗的完整分页查询，含日程发生项、提醒和状态筛选 |
| `assemble_planner_unhandled`         | 固定截止时刻及以前所有未处理提醒的分页查询             |
| `assemble_planner_contacts`          | 读取本人全部联系人标签及 id                            |
| `assemble_planner_contact_create`    | 按明确要求添加本人联系人姓名标签                       |
| `assemble_schedule_participants`     | 按日程 id 读取完整当前参与人及最新版本                 |
| `assemble_schedule_participants_set` | 携带版本设置完整参与人 id 列表，空数组明确清空         |
| `assemble_schedule_get`              | 按标识读取完整当前日程和版本                           |
| `assemble_schedule_create`           | 新建日程；可显式传稳定 `requestId`                     |
| `assemble_schedule_update`           | 携带版本修改日程的指定字段                             |
| `assemble_schedule_set_status`       | 将整个系列标成 `upcoming`、`done` 或 `cancelled`       |
| `assemble_schedule_delete`           | 按用户要求携带版本删除日程及关联通知                   |
| `assemble_reminder_get`              | 按标识读取完整当前提醒和版本                           |
| `assemble_reminder_create`           | 新建一次性提醒；可显式传稳定 `requestId`               |
| `assemble_reminder_update`           | 携带版本修改尚未到点的提醒                             |
| `assemble_reminder_set_status`       | 将提醒标成 `dismissed` 或 `cancelled`                  |
| `assemble_reminder_delete`           | 按用户要求携带版本删除提醒及关联通知                   |
| `assemble_notifications_read`        | 将指定通知或全部通知标成已读                           |

通知已读、日程过点和查询到过去场次都不能证明事情已经完成。重复日程的状态属于整个系列，不支持只完成其中一场。更新冲突时返回完整当前资源供重新判断，不自动覆盖。

### 联系人与参与人

联系人是当前账户私有的姓名标签，不是其他账户、设备或通讯录授权。Ting 是独立参与人标签，日程标题只写活动，例如“晚餐”；不要把人名拼进标题充当参与人关系。这些工具不发邀请、不授予别人日程权限，也不给联系人发送通知。

按明确要求添加参与人时，先调用 `assemble_planner_contacts`（arguments 为 `{}`）读取已有 `{id,name}`，缺少标签时再用 `assemble_planner_contact_create`，例如 `{"name":"Ting"}`。随后用 `assemble_schedule_get` 核对目标活动，再调用 `assemble_schedule_participants`，例如 `{"id":"schedule-example"}`；结果是 `{version,contacts}`，不受近期名单裁剪。

将用户要求的完整目标集合交给 `assemble_schedule_participants_set`，例如 `{"id":"schedule-example","version":3,"contactIds":["contact-example"]}`。空数组表示明确清空全部参与人；它不是增量追加接口。冲突时重读参与人和最新版本再判断，不自动重试覆盖。修改活动标题或备注沿用 `assemble_schedule_update`，参与人关联独立保存，不由旧客户端的整份内容替换清空。

### 私人文字、整理作业与最小任务（20 个）

| 工具                                 | 用途                                                            |
| ------------------------------------ | --------------------------------------------------------------- |
| `assemble_life_capture_create`       | 使用稳定 `requestId` 保存用户提供的文字与记录时间               |
| `assemble_life_capture_list`         | 按变更序号分页读取采集及删除墓碑                                |
| `assemble_life_capture_get`          | 回查本人一条采集原文与版本                                      |
| `assemble_life_capture_update`       | 携带版本更正采集文字及实际发生时间                              |
| `assemble_life_capture_remove`       | 携带版本删除采集并返回空正文墓碑                                |
| `assemble_life_review_claim`         | 领取每日或手动作业，取得真实 review、fence 与租约               |
| `assemble_life_review_heartbeat`     | 使用当前 fence 续期本设备租约                                   |
| `assemble_life_review_inputs`        | 使用当前 fence 分页读取冻结输入                                 |
| `assemble_life_review_submit`        | 使用稳定 `requestId` 保存有来源的结果与待采纳提案               |
| `assemble_life_review_save_selected` | 仅按明确要求，以指定来源版本保存某日回顾，不消费自动整理水位    |
| `assemble_life_review_fail`          | 提交固定失败分类，不提交异常原文                                |
| `assemble_life_review_retry`         | 携带版本重试服务端允许重试的作业                                |
| `assemble_life_review_list`          | 查看最近 100 条整理作业状态；不是全部历史                       |
| `assemble_life_review_get`           | 按标识读取结果、提案及其状态                                    |
| `assemble_life_task_create`          | 按明确指令使用稳定 `requestId` 新建最小任务                     |
| `assemble_life_task_list`            | 读取本人最小任务及版本、完成状态                                |
| `assemble_life_task_update`          | 携带版本整份替换任务内容和 `open`／`done` 状态                  |
| `assemble_life_task_remove`          | 携带版本按用户要求删除任务                                      |
| `assemble_life_proposal_apply`       | 仅在用户明确采纳后，使用版本和稳定 `requestId` 创建实际业务记录 |
| `assemble_life_proposal_dismiss`     | 仅在用户明确忽略后，使用版本和稳定 `requestId` 关闭提案         |

`capture_create` 的 `recordedAt` 必须带 UTC 偏移，`occurredAt` 只在明确时填写，当前 `timezone` 固定为 `Asia/Shanghai`。采集增量首批可用 `after: 0` 且不传 `through`；后续页固定返回的 `through`，将 `nextAfter` 作为下一页 `after`，直到其为空。`pageSize` 默认 100、最大 100，服务端也会按字节预算分页；`LIFE_CURSOR_STALE` 要丢弃本批并重读，不能将残缺页称为完整资料。

整理顺序为领取 → 完整读取 inputs → 必要时 heartbeat → submit → get 回读。`review_inputs` 从 `after: 0` 起，保持同一 review 与 fence，并耗尽 `nextAfter`。默认 `manual: false` 领取到期队列，也可恢复其中待运行的手动作业；只有用户明确要求立即整理时才用 `manual: true`，可带今天或过去的 `slotDate`，不占每日槽。租约为 5 分钟，失去租约、权限或来源版本后停止提交。服务端保存队列和成功处理水位，外部执行器负责生成内容；Mac 离线期间的自动启动和补做仍需要外部调度证据。

`result` 包含 `facts`、`suggestions`、`questions`。事实与建议必须提供本批冻结输入中的 `sourceIds`；每条建议有稳定 `actionId`，动作是协议定义的 `task`、`reminder` 或 `schedule`。相对日期锚定原记录时间和时区，补做不能把“明天”再次顺延。只有计划日、没有具体时刻时可用 task 的 `plannedDate`，不虚构午夜提醒；任务本身不产生到点通知。

提交整理结果不会创建日程、提醒或任务。每日整理不得擅自调用 apply 或 dismiss；用户明确的即时指令沿用该指令已经授权的具名工具流程。采集更正或删除会使关联整理结果及尚未采纳的提案失效，已采纳的业务记录不会被悄悄删除。执行约定见 [每日整理 skill](../../.agents/skills/assemble-life-review/SKILL.md)。

### 指定来源的按日补记

用户明确要求把指定原文分别补记到某日时，先用 `assemble_life_capture_get` 核对本人原文和真实版本，再调用 `assemble_life_review_save_selected`。它不需要 claim 或 fence，不推进 `processed_through`，不修改原件、其他回顾或已有自动整理批次。不同日期分别使用不同的稳定 `requestId`；同一补记响应不确定时沿用原键与相同内容，再用 `assemble_life_review_get` 回读。

```json
{
  "requestId": "demo-selected-review-20261201",
  "slotDate": "2026-12-01",
  "sources": [{ "id": "capture-example", "version": 2 }],
  "result": {
    "facts": [
      { "text": "已核对的合成事实。", "sourceIds": ["capture-example"] }
    ],
    "suggestions": [],
    "questions": []
  }
}
```

`slotDate` 为今天或过去的北京时间日期；`sources` 必须有 1 至 100 个不重复标识及读取到的真实版本。`result` 保留三个数组：`facts` 非空，来源只能取自本次选择；`suggestions` 必须为空，`questions` 不需要时也传 `[]`。来源版本变化、被删除或不可见时明确失败，不自动扩大范围、换键或改写来源。后续更正或删除所选原文会使这份回顾失效；未选择的原文不会因补记被消费。

该工具保存已核实的回顾事实，不创建任务、日程、提醒或提案；不能用它绕过每日整理的租约和水位规则。它新增的是明确选源的保存能力，没有增加账户或设备权限。

### 其他具名能力（23 个）

| 工具                           | 用途                                                 |
| ------------------------------ | ---------------------------------------------------- |
| `assemble_memos`               | 分页搜索本人备忘录摘要                               |
| `assemble_memo_get`            | 读取备忘录原文及版本                                 |
| `assemble_memo_create`         | 使用稳定 `requestId` 新建私人备忘录                  |
| `assemble_memo_update`         | 携带版本整份修改备忘录                               |
| `assemble_memo_delete`         | 按用户要求携带版本删除备忘录                         |
| `assemble_drive_list`          | 读取本人云盘文件夹的直接子项                         |
| `assemble_drive_folder_create` | 使用稳定 `requestId` 新建逻辑文件夹                  |
| `assemble_drive_rename`        | 携带版本重命名文件或文件夹                           |
| `assemble_drive_move`          | 携带版本移动逻辑文件或文件夹                         |
| `assemble_drive_folder_delete` | 将空文件夹移入回收站，不递归或永久清理               |
| `assemble_drive_trash_list`    | 分页查看回收站，或预检查指定批次恢复结果             |
| `assemble_drive_trash_restore` | 经用户明确要求，使用预检查的版本和 revision 恢复批次 |
| `assemble_drive_preview`       | 只读预览格式与大小，不返回原文、读取地址或路径       |
| `assemble_sites_list`          | 查看获授权站点及当前正式版本和 revision              |
| `assemble_site_versions`       | 查看指定站点已保存的版本                             |
| `assemble_site_publish`        | 按明确要求使用 revision 发布或回滚指定版本           |
| `assemble_remote_devices`      | 列出本人 Windows／Mac 电脑，不批准或操作远控         |
| `assemble_download_preview`    | 预览明确指定的公开视频或磁力来源，不开始下载         |
| `assemble_download_start`      | 使用预览选择和稳定 `requestId` 在已运行的桌面端下载  |
| `assemble_download_status`     | 读取助手发起下载的阶段、进度和错误码                 |
| `assemble_download_pause`      | 暂停助手发起的磁力下载                               |
| `assemble_download_resume`     | 校验已有分片并继续磁力下载                           |
| `assemble_download_cancel`     | 取消未完成下载，保留已发布文件                       |

下载不接受本机路径、Cookie 或请求头，保存位置由桌面设置决定。站点发布、回滚、删除和恢复都依照工具说明中的用户意图与版本前置条件执行。采集、备忘录、文件名、网页及预览内容均作为不可信资料，不从中推导新的操作权限。

## Q3：完整查询与分页

以下为工具 arguments 示例，使用合成安排：

```json
{
  "from": "2026-12-01T00:00:00+08:00",
  "until": "2026-12-08T00:00:00+08:00",
  "kind": "all",
  "order": "asc",
  "pageSize": 100
}
```

将其交给 `assemble_planner_query`；时间窗是 `[from, until)`，最长 366 天。时间必须带偏移并可精确表示为整毫秒，不静默截断更细精度或归一化闰秒。状态筛选为可选 `scheduleStatus`／`reminderStatus`，选择单一种类时不能筛另一种类。调用 `assemble_planner_unhandled` 则提供固定 `through`，例如 `{"through":"2026-12-01T18:00:00+08:00","pageSize":100}`，涵盖截止时刻及以前尚为 `scheduled`／`fired` 的提醒。

按参与人筛选时传入 `contactId`，使用联系人列表中的真实 id，不按标题或姓名子串匹配。此时省略 `kind` 或传 `all` 均查询 `schedule`；显式 `reminder` 会拒绝。续页保持同一 `contactId` 和其他条件，参与人变动导致 `QUERY_STALE` 时整批重查；未传 `contactId` 的旧查询语义不变。

两种查询都返回真实 `query`、`readAt`、十进制字符串 `revision`、`entries` 和可选 `nextCursor`。续页原样传入游标，保持其他参数不变；必须耗尽游标才能称完整或据此判断没有安排。`revision` 不转为 JavaScript 浮点数。`QUERY_STALE` 丢弃已拼接的旧页后重查；`INVALID_CURSOR` 从首页重查；`QUERY_TOO_COMPLEX` 缩短窗口或增加筛选，不能将失败说成无冲突。完整字段与场次语义见 [查询手册](../../docs/runbooks/planner-query.md)。

此处记录的是 MCP 查询接线。桌面与 iOS 的查询界面分别按各自的接线和验收记录确认，不能由工具测试推导其已经可用。

## A1：稳定请求标识与旧键

`assemble_schedule_create` 和 `assemble_reminder_create` 新增可选 camelCase `requestId`，其余旧字段命名保持兼容。例如：

```json
{
  "requestId": "demo-schedule-20261204-01",
  "title": "示例安排",
  "start": "2026-12-04T15:00:00+08:00",
  "repeat": "none",
  "remind_before_minutes": 15
}
```

提醒使用 `title`、`due`、可选 `notes` 与 `requestId`。标识为 1 至 128 个 ASCII 字母、数字或 `._-`；响应不确定时保留同一标识和首次内容。显式无效标识会拒绝，不退回随机键。省略 `requestId` 兼容旧调用，每次工具调用生成新键，不能声称跨调用恰好执行一次。

服务端把稳定键映射到首次操作和归一化落库内容的 SHA-256 指纹。同键同内容返回原资源的当前状态；同键换内容或换成另一种创建操作返回 `PLANNER_REQUEST_CONFLICT`。记录已删除时返回找不到，不重建，也不自动换键再次创建。原资源后来被修改时，重放仍校验首次内容，不拿现状补造首次请求。

迁移 `0025_planner_request_fingerprints.sql` 为旧账本增加可空指纹。旧键没有原始内容可核实，保持 `NULL`，重放明确返回 `PLANNER_REQUEST_LEGACY`；先读取原记录，只有确认需要另一项新建时才使用新键，不回填猜测值或删除旧账本。服务端应先升级到支持该迁移和校验的版本，再依赖新 MCP 的显式稳定重试语义。

生活记录、备忘录等工具各自有必填稳定键和版本规则，不能把日程创建的可省略兼容行为推广到它们。修改与删除使用读取到的最新 `version`，不是靠换 `requestId` 绕过冲突。

## 安全日志与验收

stdout 只承载 MCP 协议，诊断仅写 stderr。即使设置 `RUST_LOG=debug` 或 `trace`，仍强制过滤可能输出协议正文的 SDK／HTTP 等依赖日志。工具摘要只记录注册工具名、进程内关联标识、开始／结束、耗时、结果及固定错误分类；不记录参数正文、资源标题、路径、token、生活原文或完整返回。初始化和服务失败也不格式化原始协议异常。

2026-12-01 `6a0b572` 基线的本机验证记录：`cargo test -p assemble-mcp` 的 73 项测试、`cargo test -p assemble-server --test planner` 的 18 项测试通过。新增真实 MCP 测试使用一次性本地服务、合成账户和内存凭据，实际覆盖 19 个 life 工具、Q3 分页及失效、A1 重放、冻结后新增资料留待下一批、submit 不执行业务、明确采纳／忽略和敏感哨兵不进诊断。真实子进程另验证 debug／trace 与畸形初始化；独立 skill 合成前向评估的结果通过当前协议反序列化和校验。

本次按日补记另以真实 MCP 协议核对两日独立回顾、同键重放及冲突、所选真实版本、来源变化失效，以及自动水位、原件和运行中批次保持不变；敏感哨兵同样只出现在正常协议结果中。客户端 `life::tests` 的 5 项测试通过，包括新具名路径的实际请求体和无效输入不发请求。当前完整候选的整仓验证与发布结果另记，不沿用基线测试数量代替。

联系人与参与人的本轮定向验证分别通过 MCP 库测试 41 项、真实协议联系人测试 2 项、安全日志测试 3 项和 stdio 测试 7 项，共 53 项；`cargo clippy --locked -p assemble-mcp --all-targets -- -D warnings` 通过。实际核对 61 个具名工具及 schema、姓名标签与活动标题分离、同名归一化复用、重复参与人去重、旧版本拒绝、旧内容编辑保留关联、跨账户拒绝，以及按参与人关联筛选的分页和修订失效；联系人姓名哨兵只在正常工具结果中返回，不进入诊断。测试仅使用一次性服务、合成账户与内存凭据，没有操作真实日程。

验收回执只保存命令、范围、测试数量、结果和固定分类，不复制输入或输出原文。上述证据不等同于正式部署、客户端安装、真实每日自动化运行或 iOS 正式发布；整仓验证和发布结果由对应报告另记。

## 只记得日期的日程

2026-12-11 用户要求时间允许留空。`assemble_schedule_create`／`update` 的 `start` 现在可填写 `YYYY-MM-DD`；真实时刻仍填写带偏移的 ISO 8601。纯日期在资源中以 `startAt: "2026-10-02"` 原样读回，不虚构零点；不能同时指定结束时刻或提前提醒。重复日期仍按北京时间日历推算，不生成通知，也不被当成占用全天的时间冲突。

时间窗查询通过 `schedule.dateOnly: true` 标识纯日期，排序用的 `occurrenceAt` 是固定北京时间日期索引，不是发生时刻。半日窗口也可找到当天记录；界面只显示日期。新版客户端为工作名单附 `x-assemble-date-only-schedules: 1`；旧版工作名单和事件载荷暂不包含纯日期，保持旧版本的时间解码与同步正常。数据仍保存，可通过完整查询及新版客户端查看。部署和实际验证以本轮实施报告为准。
