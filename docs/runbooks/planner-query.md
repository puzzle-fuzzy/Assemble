# 日程与提醒查询

本接口读取当前账户保存的记录与重复规则，和用于通知对账的 `/v1/planner` 工作名单分开。不生成通知，不标已读，也不推断某一场实际发生或完成。

## 时间窗

`GET /v1/planner/agenda` 使用设备令牌，参数如下：

| 参数             | 含义                                                          |
| ---------------- | ------------------------------------------------------------- |
| `from`、`until`  | 必填、带时区的 RFC 3339，精确到毫秒，半开区间 `[from, until)` |
| `kind`           | `all`（默认）、`schedule`、`reminder`                         |
| `contactId`      | 可选，筛选与该联系人关联的日程，需同时传 `kind=schedule`      |
| `scheduleStatus` | 可选，`upcoming`、`done`、`cancelled`，筛当前系列状态         |
| `reminderStatus` | 可选，`scheduled`、`fired`、`dismissed`、`cancelled`          |
| `order`          | `asc`（默认）或 `desc`                                        |
| `pageSize`       | 默认 100，最小 1，最大 200                                    |
| `cursor`         | 上一页的 `nextCursor`，保持其他参数不变原样续读               |

选择单独一种资源时，不能带另一种资源的状态筛选。窗口最多 366 天；边界必须按毫秒对齐，不接受无时区或纳秒精度后再悄悄截断。接口将同一时刻的不同 offset 统一为 UTC；显示时区的今天／本周边界由调用方计算，不能固定加 24 小时替代夏令时日界线。

无结束时间的日程按时点纳入；有结束时间的场次只要与窗口相交就纳入，保留真实场次起止，不裁成窗口起点。结束恰好等于 `from` 不纳入，开始恰好等于 `until` 不纳入。提醒按 `dueAt` 是否落在窗口内纳入。

重复日程沿用固定北京时间业务月历与原来的月底钳制规则，同一系列的多场分别返回。窗口查询直接计算场次序号范围并惰性遍历，不从系列创建日期逐天扫描；它的远年查询不使用旧通知枚举的千年步数保护。当前状态、标题或规则属于整个系列；过去场次不代表实际完成，旧规则也不会被重建为编辑历史。

## 到点未处理

`GET /v1/planner/unhandled-reminders` 接受必填 `through`，以及相同的 `order`、`pageSize`、`cursor`。`through` 是固定的、带时区且按毫秒对齐的截止时刻；每次续页沿用它，不重新取现在时间。

查询包含 `dueAt <= through` 且状态为 `scheduled` 或 `fired` 的提醒，包括调度尚未推进状态的记录，不受工作名单的七天裁剪影响。已办完和已取消的提醒排除。该路径不补发通知，不用未读通知推断是否已处理。

## 回应与续页

回应包含规范化的 `query`、`readAt`、`revision`、`entries`；存在下一页时才有 `nextCursor`，不返回伪总数。回应中的 `query` 不含输入游标。

时间窗条目按 `kind` 区分：日程有 `occurrenceAt`、可选 `occurrenceEndAt` 与 `schedule` 摘要；提醒有 `reminder` 摘要。摘要包含资源标识、版本、当前状态、标题；日程另含地点与重复种类，提醒另含 `dueAt`。未处理回应直接返回提醒摘要。备注与完整内容经 Q1 的 `/v1/schedules/{id}`、`/v1/reminders/{id}` 回读，不为每个场次复制到分页中。

排序键为真实时刻、资源种类（日程在提醒之前）、ASCII 标识；降序反转整个键。同一系列按不同出现时刻区分。不要仅按资源标识去重场次。

`revision` 是账户级日程与提醒修订号，采用 canonical 非负 i64 十进制字符串，不转为 JavaScript 浮点数。新增、删除和真实字段变化在原事务内推进；事务回滚也回滚修订号，维护导入和到点状态推进同样覆盖。普通通知生成或标已读不推进它，因而它不能充当整个 `Planner` 或全局快照的顺序号。

每页在同一个 SQLite 读事务中取得修订号和内容。游标签名绑定当前账户、路径种类、规范化筛选、窗口／截止时刻、顺序、页大小、修订号和末尾排序键。游标不承担授权，每次仍核验设备和账户；不能跨账户、换筛选或调整页大小续页。

| 错误                    | 处理                                                       |
| ----------------------- | ---------------------------------------------------------- |
| 400 `INVALID_REQUEST`   | 修正缺失、未知或不合法的参数，或缩小超过 366 天的窗口      |
| 400 `INVALID_CURSOR`    | 从第一页重新查；包括游标被修改、换账户／查询或服务进程重启 |
| 409 `QUERY_STALE`       | 丢弃已拼接的旧页，重新读取整个查询，不追加新版本的页       |
| 422 `QUERY_TOO_COMPLEX` | 缩小窗口或增加资源／状态筛选；没有返回被悄悄裁掉的部分页   |

游标签名密钥只在当前服务进程的 Rust 内存中随机生成，不需要部署新凭据；随机源不可用时明确拒绝，不降级为无签名游标。服务重启会使旧游标失效。一次时间窗查询最多评估 10,000 条候选记录和 100,000 个场次，输出最多 200 条；这是单次计算保护，不是账户条数或容量配额。到点未处理使用专用索引和 SQL keyset 续页。

## 接入与升级

Rust 客户端方法为 `Client::planner_agenda`、`Client::unhandled_reminders`，校验参数后发具名 GET 请求；409、400 和 422 原样交给调用方，不自动拼页或覆盖冲突。

### 桌面日历与一起的人

侧栏的「日程」默认左侧显示月历，右侧显示选中日期的日程。选中日期也用于预填新日程。「全年」可以从十二个月定位日期，「近期」提供近期工作名单与提醒。侧栏独立的「通讯录」按人浏览关联日程。各入口都沿用同一个日程标识打开详情。在详情里维护「一起的人」，姓名标签显示在独立的标题前，例如 `Ting` `观看《悲惨世界》`。

`GET/POST /v1/planner/contacts` 读取和创建账户私有联系人。`GET /v1/schedules/{id}/participants` 返回联系人及日程版本，`PUT` 接受当前 `version` 和完整的 `contactIds` 列表。实际变更同时推进日程版本和账户修订号，并写入审计。遇到版本冲突时重新读回日程后再选择。旧客户端编辑日程时会保留已有联系人。迁移 `0027_schedule_participants.sql` 增加联系人和关联表。

### MCP 查询

`assemble_planner_query` 接受与时间窗接口一致的 camelCase 参数 `from`、`until`、`kind`、`contactId`、`scheduleStatus`、`reminderStatus`、`order`、`pageSize`、`cursor`。按联系人筛选时，工具会将省略的 `kind` 或 `all` 归一化为 `schedule`。`assemble_planner_unhandled` 接受固定 `through` 以及 `order`、`pageSize`、`cursor`。时间必须带偏移且精确到整毫秒；工具拒绝亚毫秒或闰秒被静默归一化。联系人和参与人使用 `assemble_planner_contacts`、`assemble_planner_contact_create`、`assemble_schedule_participants`、`assemble_schedule_participants_set`。完整工具清单见 [MCP 说明](../../apps/mcp/README.md)。

工具返回真实 DTO 的 JSON，保留规范化 `query`、`readAt`、字符串 `revision`、`entries` 和可选 `nextCursor`，不自动拼页。继续使用同一筛选、边界、顺序和页大小，原样传回游标；未耗尽游标不能声称查询完整或没有冲突。收到 `QUERY_STALE` 要丢弃已拼接页并重新查询，`INVALID_CURSOR` 从首页重查，`QUERY_TOO_COMPLEX` 缩短窗口或增加筛选。未处理查询翻页时固定 `through`，不在每一页重新取现在时间。

`assemble_planner` 保留近期工作名单语义；完整历史按窗口查询，备注和完整当前内容按 `assemble_schedule_get`／`assemble_reminder_get` 回读。过去日程场次按当前重复规则展开，不代表实际参加、完成或过去规则的历史重建。读取不标通知已读、不改状态、不补发提醒。

### MCP 新建的稳定请求标识

`assemble_schedule_create`、`assemble_reminder_create` 接受可选 `requestId`，通过 `Idempotency-Key` 交给服务端。跨调用重试必须保持同一标识与首次归一化内容；省略仍兼容旧调用，但每次工具调用生成新键，不能保证跨调用去重。标识为 1 至 128 个 ASCII 字母、数字或 `._-`，无效值明确拒绝。

迁移 `0025_planner_request_fingerprints.sql` 增加首次内容指纹：同键同内容返回原资源当前状态，同键换内容或创建种类返回 `PLANNER_REQUEST_CONFLICT`；原记录删除后返回找不到，不会复活。旧账本没有原始内容指纹时保留 `NULL` 并返回 `PLANNER_REQUEST_LEGACY`，不根据当前资源回填；先回读原记录，明确需要另一项新建后才使用新键。修改和删除仍按真实版本核验，不靠换键绕过冲突。

2026-12-01 的本机验收包括 MCP 全包 73 项与服务端 planner 18 项测试。真实 MCP 协议测试覆盖历史查询、分页修订、失效后重查、显式新建重放和内容冲突；验收摘要仅记命令、范围、数量与结果，不保存查询正文或生活原文。该证据不代表 Mac 查询界面、正式部署或真实每日执行已验收。

迁移 `0021_planner_agenda.sql` 增加账户修订列、真实行变更触发器和查询索引，不修改旧迁移。已有数据的初始查询修订号为 `"0"`，内容、版本及历史时间保留；后续真实变更才推进。`/v1/planner` 与 `PlannerChanged` 同样携带修订号，各端样本同步更新；桌面 SSE 仍只作失效信号后重新读取，独立的 `snapshotRevision` 顺序不变。

发布顺序为先升级服务端，再更新桌面／iOS／MCP 客户端。新客户端要求服务端返回真实修订号，缺失或格式错误会拒绝解码，不用默认 `0` 伪装成有效修订。
