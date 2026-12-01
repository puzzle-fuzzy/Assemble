# 随手记与 Codex 整理

首批支持文字。服务端、Rust client、MCP 与 iOS 共用协议 `assemble_protocol::life`，iOS 的 `life.json` 由 Rust 测试生成。正式服务已升级到 `6a0b572099ba`。Mac MCP 已接入本机配置，真机回顾与 18:00 自动化待验收。[服务端发布记录](../reports/2026-12-01-life-server-release.md)

## 手机使用

登录后进入“随手记”，写文字并保存。先保存本机，再显示待同步或服务端已收；网络失败保留待传项，重新打开和刷新会用原键重试。切换来源或账户后只同步当前 scope。原件可编辑或删除；到期的失败提醒先核对，用户明确选择后才能清掉本机待传项。

“创建提醒”提供明确标题与时刻，直接走既有提醒业务；自然语言笔记不会冒充已经设置了即时提醒。已同步的提醒沿用现有本地通知流程，手机没有打开过时新增安排并不会自动进入系统队列。

回顾区显示最近 100 次运行，可查看事实、问题、来源和提案。采纳一项才创建对应资源；忽略不创建。待办区支持完成和重新打开，有计划日但没有时刻的事项不会被编码为午夜提醒。原件改动后旧结果会失效，已采纳资源仍保留。

## Mac 手工整理

构建并配置新版 `assemble-mcp`，通过它自己的 `login` 登录为一台设备；不读取或复制桌面令牌。按 [MCP 说明](../../apps/mcp/README.md)接入后，在需要整理的生活会话使用项目 skill [assemble-life-review](../../.agents/skills/assemble-life-review/SKILL.md)。缺工具、未登录或服务不支持时先报告缺口，不能改用 SQL 或任意 HTTP 写入。

1. `assemble_life_review_claim` 使用稳定 `requestId`。现在补做传 `manual:true`，可选过去或今天的 `slotDate`；计划执行传 `manual:false`，不传日期。
2. 使用返回的运行标识与 fence，调用 `assemble_life_review_inputs` 完整续页，直到 `nextAfter` 为空。较长运行用 heartbeat 续租；五分钟租约丢失后旧 fence 不可提交。
3. 需要行程时通过 `assemble_planner_query` 查相关时间窗并完整续页；未处理项用固定 `through` 的 `assemble_planner_unhandled`。近期工作名单不代表完整历史。
4. 整理 `facts`、`suggestions`、`questions`。事实与建议必须引用本次输入标识；每个建议使用稳定 `actionId`。相对日期锚定原件时间，不虚构地点、结束时间或提醒时刻。
5. 以稳定提交键调用 `assemble_life_review_submit`，响应不明时原键重试，再 `get` 回读。整理过程不自动采纳提案。

每日槽只处理上次成功水位后的有效变更，普通手动运行也使用这段增量。默认领取可继续已排队的手动重试，因此实际以返回的 `manual` 和 `slotDate` 为准。

## 按天补记

用户要求按天整理指定原文时，使用 `assemble_life_review_save_selected`。先读目标原文当前版本，再为每一天提交 `requestId`、`slotDate`（北京时间 `YYYY-MM-DD`）、`sources`（1～100 条有明确 `id` 和 `version` 的原文）和 `result`。结果包含至少一条有出处的事实、空的 `suggestions` 和必要的 `questions`。以用户指定的发生日期保存，已整理过的原文也可以选择。手机按原有回顾界面显示日期、事实和来源。

一次事务保存回顾、来源版本、稳定回执和审计，不领取普通队列，也不推进它的水位。成功后按回顾标识读回。响应不明时用原键和原内容重试。同键不同内容、来源版本变化和不可见来源分别明确拒绝。原文编辑或删除使旧回顾失效，需要重新核对原文并用新请求保存，普通运行的 `retry` 不负责恢复按天补记。

## 定时与恢复

服务端维护最近到期的北京时间 18:00 槽，队列与输入进度落数据库。Mac 离线时原件仍可保存，恢复后手动领取或下次计划触发可继续未完成批次。积压时每次完成一条再领取下一条，并限制单次整理时长与批次数。只有同一次领取的传输重试沿用原键，每次新领取使用新请求标识。已完成领取的原键可能返回空，即使其他作业还在排队。服务端也离线时按最近到期槽补做。

启用应用定时任务前，先升级正式服务到含迁移 24／25 的候选、接通新版 MCP、选择生活整理会话，并在那个环境完成真实手工闭环，再使用 Codex 的自动化工具设置每日 18:00。不要把开发会话当生活资料库，不编辑应用内部调度文件。当前尚未创建新自动化。

外部不可用会排队退避，最多自动尝试三次；租约过期可由后续领取恢复。`invalidResult` 进入失败状态；需要重试时先读取当前版本再调用 `retry`。输入改变或设备被撤销后停止旧执行，不强行覆盖。手机回到前台同步结果；未接 APNs，不宣称后台送达。

## API 与错误

接口位于 `/v1/life/`，逐次核验已登录设备，响应 `Cache-Control: no-store`。写入带稳定请求标识或当前版本；具名路由由 `apps/server/src/life/mod.rs` 定义，不提供任意路径或 SQL 工具。

| 资源 | 接口                                                                                |
| ---- | ----------------------------------------------------------------------------------- |
| 原件 | GET／POST `captures`；GET／PUT／DELETE `captures/{id}`                              |
| 回顾 | GET `reviews`、`reviews/{id}`；POST `reviews/claim`、`reviews/selected`             |
| 执行 | POST `reviews/{id}/heartbeat`、`result`、`fail`、`retry`；GET `reviews/{id}/inputs` |
| 待办 | GET／POST `tasks`；PUT／DELETE `tasks/{id}`                                         |
| 提案 | POST `proposals/{id}/apply`、`dismiss`                                              |

原件分页 `after` 默认 0，`pageSize` 默认 100、最大 100。第一页给出固定 `through`，续页沿用它与 `nextAfter`；有写入造成 `LIFE_CURSOR_STALE` 时丢弃拼接结果，从第一页重读。原件删除返回正文已清空的 tombstone。回顾输入按 `position` 续页，同时绑定 fence。单页按 1 MiB 正文预算收敛，可能不足指定条数，必须看续页字段。

| 错误                    | 处理                                           |
| ----------------------- | ---------------------------------------------- |
| `LIFE_REQUEST_CONFLICT` | 同键不同内容；先核对原动作，不能换键盲目重写   |
| `LIFE_CURSOR_STALE`     | 放弃旧分页并重新读取                           |
| `LIFE_LEASE_STALE`      | 停止旧执行，读取运行状态后重新领取             |
| `LIFE_INPUT_CHANGED`    | 旧输入已失效，按当前原件重新整理               |
| `LIFE_REVIEW_BACKOFF`   | 等待退避期限，不绕过尝试身份                   |
| 401／404                | 分别处理授权失效或不可见／已删除，不跨账户查找 |

## 维护与验收

结构由新迁移 `0024_life.sql` 与 `0025_planner_request_fingerprints.sql` 添加，不改既有迁移或账本。备份必须包括 SQLite，生活原文不另存公开文件。诊断日志不写原文、地点正文、凭据及完整参数结果。

`bun run verify` 验证共享协议、HTTP、client、MCP 和构建；`bun run ios:test` 检查 Swift 规则与样本；`bun run ios:simulate` 对一次性服务端和专用模拟器走文字保存、即时提醒、回顾、来源及采纳，再走既有通知生命周期。不触碰真实账户或用户模拟器。实际 Mac Codex 定时运行、真实 iPhone 和后台推送须分别取证。
