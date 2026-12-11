# 2026-12-11 网页快传实施记录

## 需求与交付范围

用户要求从桌面端转向独立网页，让两个不登录的用户直接传文件，兼顾局域网和公网，并明确要求纳入 WebRTC。本轮新增 `/quick/` 页面、匿名临时房间、浏览器加密与服务端有界信箱；没有部署到正式服务器、提交或推送本轮工作，也没有建立正式测试账户。现有桌面传输、云盘、数据库迁移与 macOS 标题栏没有因快传而改动。

发送方选一个文件后生成一次性链接/二维码；接收方确认后才发文件内容。连接优先 WebRTC，STUN 发现公网候选；协商失败或通道断开后切换本站 HTTPS 加密中转，直连中断的当前文件从头重发一次。页面显示真实通道、进度、速度，并提供拒收、取消与继续发送。中英文、共享主题与手机宽度布局已接入。

规则位于 `crates/assemble-quick-transfer`，HTTP 适配在 `apps/server/src/quick_transfer.rs`，页面在 `apps/quick-transfer-web`；Rust/TypeScript 共同核验 `crates/assemble-protocol/fixtures/quick-transfer.json`。账户凭据边界、临时 Cookie、加密与浏览器保存限制见[决策 0023](../decisions/0023-anonymous-web-quick-transfer.md)，操作与配置见[快传手册](../runbooks/quick-transfer.md)。

## 专项自动化

- `bun install --frozen-lockfile`、快传 TypeScript 检查、Biome、前端正式构建通过。
- `bun test apps/quick-transfer-web/src/lib/protocol.test.ts scripts/verify/translations.test.ts`：23 项通过，4200 次断言。覆盖共用样本、邀请密钥/证明分离、双向 AES-GCM、房间/帧类型绑定、重放和密文损坏。
- `cargo test -p assemble-quick-transfer`：8 项通过。覆盖独立角色授权、幂等批次、确认后释放信箱、单房间及全局背压、过期与清理、来源频率限制、小帧数量限制和每角色单个轮询等待者。
- `cargo test -p assemble-server --test quick_transfer`：3 项通过。真实 HTTP 核验匿名配对、禁止第三方认领、同源/标记头、房间及角色 Cookie 隔离、重试/确认、零账户、结束撤销及关闭等待者。
- 服务端 STUN 配置及 HTTPS Cookie 两项单元测试通过：拒绝 TURN/凭据输入，核验 Secure、HttpOnly、SameSite、路径及短期续期。
- `cargo clippy -p assemble-quick-transfer -p assemble-server --all-targets -- -D warnings` 与 Windows 目标检查通过；新纯规则 crate 已加入现有 Windows 检查。

专项日志在忽略目录 `.artifacts/quick-*.log`；协议/服务端扩大回归首次在一项旧管理登录文案断言上失败，其余目标通过。该断言已改为核验真实 `next=/admin/` 回跳目标，原 9 项管理端 HTTP 测试重跑通过。

## 真实浏览器运行

`bun run quick:e2e` 启动一次性的 Rust/SQLite 服务与两个独立 Chrome 上下文，实际读取文件、连接、传字节和核验 SHA-256。最新九项全部通过，回执及截图落在 `.artifacts/2026-12-11-quick-transfer/browser-8TaHTM/`：

| 场景               | 实际结果                                                                                                                 |
| ------------------ | ------------------------------------------------------------------------------------------------------------------------ |
| WebRTC             | 3,145,741 字节直连，收发摘要一致                                                                                         |
| 禁用 RTC           | 2,097,159 字节经 HTTPS 密文信箱中转，摘要一致                                                                            |
| 直连中断与流式保存 | 关闭第 18 次发送时的数据通道，135,266,309 字节（129 MiB + 5）自动重发并经中转完成，摘要一致                              |
| 空文件             | 0 字节正常完成，空内容摘要正确                                                                                           |
| 发送方取消         | 取消 16 MiB 内存接收传输，双方显示取消，接收方未得到可保存的结果                                                         |
| 接收方取消         | 接收方取消 16 MiB 流式传输，双方显示取消，暂存目标仍为空；撤销前先移除当前写入归属，异步写入不会把主动取消改报为保存失败 |
| 内容损坏           | 改动分块明文后重新合法加密，最终 SHA-256 不符，撤销暂存写入，目标仍为空                                                  |
| 已有目标           | 系统选择器替身选中已有内容，拒绝接收，原始内容摘要保留                                                                   |
| 网络配置失败       | 接收端配置请求失败，仍自动使用加密中转传完 1 MiB，摘要一致                                                               |

另外给接收端正常网络配置请求增加 800 ms 延迟，核验较早到达的 SDP 不被丢弃；配置请求自身最多等待六秒，不拖住中转。390 px 宽度的中文浅色、英文深色首页没有横向溢出。所有请求体均检查未出现文件名或链接原始密钥，截图不含真实接收链接。

这些是同一台 Windows 上的两个真实浏览器上下文，保存选择器由 OPFS 真实文件句柄替代；没有驱动人的鼠标或系统保存对话框。不能据此宣称完成了两台物理设备、同 Wi-Fi、跨运营商、对称 NAT、VPN 或移动 Safari 的真人验收。

## 整仓与镜像

整仓验证曾遇到两处已有测试问题：远控跨重启回归超过 Clippy 行数阈值，以及语言切换后未等异步 toast 更新。前者只给该完整顺序测试标注可读性例外；后者沿用同文件已有的 `settle()` 等待渲染，6 项语言测试重跑通过。没有更改这些业务行为。

Windows 本机整仓 `bun run verify` 通过，用时 679.3 秒：805 项界面/工具测试通过、6 项既有平台限定测试跳过，1005 项 Rust 测试通过、4 项既有忽略项未执行；包含全部前端构建、Rust 格式、全工作区 Clippy 和 Windows 检查。日志 `.artifacts/quick-full-verify-complete.log`。最终前端取消归属及接收消息长度保护另行通过类型、协议样本、Biome、正式构建、九项浏览器场景和镜像前端阶段复验。没有推送或运行本轮 macOS CI，不能把 Windows 结果当作新的 macOS 真机证据。

交付时本机临时预览为 `http://127.0.0.1:51648/quick/`，读取页面返回 200；仅供当前电脑预览，进程结束后该地址失效，不是正式或局域网分享入口。

完整 `docker build -f deploy/Dockerfile -t assemble-server:quick-local-20261211 .` 已实际尝试，在原有运行层的 Debian 软件源阶段失败：`deb.debian.org:80` 连接失败，APT 返回 100。日志 `.artifacts/quick-docker-build.log`；未生成可发布的完整服务镜像，不能把 Windows 编译或前端构建当作完整 Linux 镜像验证。

镜像前端阶段另用 `--target admin` 独立验证通过：共享锁文件、白名单上下文与四个网页应用构建全部执行成功，最终取消保护更新后再次构建并导出本机镜像 `assemble-quick-web:local-20261211`，结果记录在 `.artifacts/quick-docker-frontend-final.log`。这只是前端构建阶段，不是可发布的完整服务镜像。未修改共用 nginx、正式环境变量、Compose、正式库、账号或已签名桌面更新。

## 尚未验收的边界

正式发布与公网双设备验证尚未进行。无系统保存 API 的浏览器接收上限为 128 MiB；支持系统选择器的浏览器可流式接收更大文件，但浏览器缺少桌面硬链接式的独占发布原语，空目标被其他程序并发修改的边界见决策。没有离线局域网发现、多人/目录发送、刷新后续传或后台离线投递。
