# 2026-12-01 日志、传输指标与操作来源完整发布

用户明确要求提交、推送所有会话的调整后全量部署。业务源码冻结为 `5dc4dc306dbd059a4ad3f393bd4b3eec9b2f1a3a`，已推送 `main`，桌面版本 `0.1.170`。后续文档回执提交不改变本次已发布二进制的源码身份。

## 验证与发布身份

提交前 `bun run verify` 完整通过，用时 143.5 秒：651 项 TypeScript／工具测试、916 项 Rust 测试通过，4 项既有忽略。原生界面夹具、真实服务端传输集成的范围见[实施记录](2026-12-01-logging-and-transfer-metrics.md)，不与本次测试数量重复相加。

同一源码的三条 CI 均为 attempt 1、completed/success：

| 流程       | 运行                                                                             | 实际结果                                                          |
| ---------- | -------------------------------------------------------------------------------- | ----------------------------------------------------------------- |
| 验证       | [46595893686](https://github.com/puzzle-fuzzy/Assemble/actions/runs/46595893686) | macOS、Windows 必需任务成功，包含相应 iOS 检查                    |
| 服务端镜像 | [46595893650](https://github.com/puzzle-fuzzy/Assemble/actions/runs/46595893650) | linux/amd64 镜像构建成功                                          |
| 桌面安装包 | [46595936793](https://github.com/puzzle-fuzzy/Assemble/actions/runs/46595936793) | macOS、Windows 必需任务成功；Windows artifact ID 为 `15462236839` |

## 服务端与数据保全

正式运行 `ghcr.io/puzzle-fuzzy/assemble-server:5dc4dc306dbd`，镜像 ID 为 `sha256:c471a5664f12b2cc97f75556a72b113853f62f6671e134889a59ab74d1af6f31`，由 `deploy/push-image.sh` 经 SSH 传入。先用完整线上副本、真实三份 Compose、复制的受限配置和密钥，在无网络容器中运行检查及完整服务；健康、就绪 200、匿名受保护接口 401 均通过。

完整备份及操作回执在 `/var/backups/assemble/20261201-073933-full-5dc4dc306dbd/`，目录 0700、备份和配置文件 0600。`data-before.tar` 为 850,391,040 字节，包含 SQLite 图片 BLOB 所在数据库及全部数据文件；另有配置归档、环境副本和摘要。

正式仅停写一次，从停止到 ready 为 70.9 秒，随后 healthy、UID 10001。迁移保持 23→23，既有 SQL 字节和校验账本均未修改；`stopped-comparison.json` 为 `exact:true`、`normalizationApplied:false`，在开放服务写入前精确核对全部表列、主键、BLOB 及非数据库文件的长度、摘要、归属和权限。镜像引用以外的环境、Compose、端口、挂载和密钥不变，未修改共享 nginx。

启动后观测单独保存，不冒充保全证明：设备 `last_seen_at` 来自既有启动离线标记；DHT 的 `status`、`attempts`、`last_attempt_at` 来自正常领取抓取任务；系统通知 `state_json` 来自磁盘观测。聚合观测仍保留原始 `reviewRequired:true`，人工审查结论另存 `post-start-review.json`，不重写回执或宽泛归一化。服务已开放写入，后续故障必须保全最新数据向前修复，禁止用旧库覆盖。

正式 HTTPS 健康、就绪、管理端、影视、登录和 `/download/` 均为 200，匿名设备及管理会话为 401。公开片库仍为 158 条；《七月与安生》《同桌的你》仍为想看，《垫底辣妹》仍为已看，匿名结果不暴露备注或磁力。新 `x-assemble-request-id` 为服务端生成；实际请求已关联到 `response_headers` 与 `body_complete` 两条安全诊断记录。

## 桌面签名更新与下载目录

原 `publishRelease` 完成真实源码／CI／Windows 回执预检、`bun run build`、本地签名、Updater 签名、SSH 发送和服务器验签。`0.1.170` 已发布两个平台，公网 `/updates/latest.json` 已读回，带 no-cache 与 ETag。最终发布账本为本机 `data/local/release-ledger/1796111650282000000.json`。

| 已发布更新包         | 字节数    | SHA-256                                                            |
| -------------------- | --------- | ------------------------------------------------------------------ |
| Mac arm64 app.tar.gz | 8,165,086 | `d2f46d88fc835ea87c6b294829db59a921447e674ac8a81e49da302c3e7dd376` |
| Windows x64 NSIS     | 5,829,302 | `d9532ddb695739e2036f70539343c8874d60385543d52e1dc3a64f85dee38b14` |

[下载页](https://as.yxswy.com/download/)的首次目录发布也已完成。先用原 `publishArtifact`／`checkReleases` 在私有同盘目录生成并检查两个对象，核对归属 10001:10001、目录 0755、文件 0644；以 Linux `renameat2(RENAME_NOREPLACE)` 原子首发，存在任何旧目录都会拒绝。发布后两份包均实际执行公网 HEAD／完整 GET，附件名、长度、Content-Digest 与实际 SHA-256 全部一致。

| 下载平台    | 文件                               | 字节数    | SHA-256                                                            |
| ----------- | ---------------------------------- | --------- | ------------------------------------------------------------------ |
| macOS arm64 | `Assemble-0.1.170-macos-arm64.dmg` | 8,669,115 | `0cb79b52e9f7e5ba0624ba2a12e84868bbea35b71898032dd2f2bacecc5b15f6` |
| Windows x64 | `Assemble-0.1.170-windows-x64.exe` | 5,829,302 | `d9532ddb695739e2036f70539343c8874d60385543d52e1dc3a64f85dee38b14` |

### 本次维护调整与失败记录

GitHub CLI 下载 Windows artifact 超时，改由 GitHub connector 取回同一原始 ZIP。真实 artifact 元数据与本机 ZIP 的大小 14,439,082 字节、SHA-256 `95cbdb8eedfb707999a3c4254fdde4a102ea4a48a5ceeca0aea0a7101f4c7358` 一致。窄适配只替换指定下载的运输步骤，拒绝遍历、链接和意外成员；原 CI 构建回执字节不改，源码、CI、版本、run/attempt、EXE 长度与摘要仍由原流程校验。未伪造 CI 结果、构建回执或成功缓存，也未保存签名 URL。

第一次本机打包签名完成后，发布前重新读取验证流程遇到 `GITHUB_UNAVAILABLE`，真实账本为 `PREFLIGHT_CHANGED`、`serverAction:not_attempted`。仅给已识别的 `gh api` 传输失败增加最多三次真实重试，成功响应及 CI 语义失败原样处理；随后重跑完整原发布流程成功。运输适配 4 项 TS 测试、9 项 Python 3.9.6 自测通过。

标准构建目前先生成 DMG、后给 `.app` 补本地签名，不能从最终 `.app` 推断旧 DMG 内签名。因此本轮保持源码冻结，用签后 `.app` 独立维护重制下载 DMG。实际制作、UDZO 检查、只读挂载、镜像内版本／签名／应用树摘要比对均通过；源应用不变，原标准 `build-receipt.json` 保持原字节，另存 `maintenance-dmg-repack` 回执，不将新 DMG 冒充原回执中的旧摘要。未声称 Developer ID、公证或 Windows Authenticode 签名；日常构建顺序尚未修改。

隔离演练曾遇到 Docker `--rm` 异步移除竞态，修正为按已确认容器 ID 有界重试并重新演练；正式服务未因此停止。下载目录第一次 prepare 又被 Docker 模板语法错误拦截，未创建暂存目录或改动公开目录；只读确认并修正后重跑成功。失败回执均保留，未改写为成功。部署工具 19 项、下载首发工具 13 项、DMG 工具 8 项隔离自测分别通过；这些测试不能替代本次实际 Linux／DMG 操作证据。

## 本机与真机边界

本机 Mac 已通过既有应用内“检查更新”和“立即更新并重新打开”，从 `0.1.159` 升为 `0.1.170`；关于页显示 `正式版本 - 0.1.170.5dc4dc3`，实际重启及 `codesign --verify --deep --strict` 通过。首次启动停在钥匙串读取处，由本人完成受保护的系统授权后，实际关于页确认新版且“已连接”；回到传输页核对原完成记录保留，登录恢复成功。操作者未读取或复制钥匙串凭据。

MCP 已从同一业务源码构建并本地签名，恢复原 ZCode 配置指向的发布可执行文件；实际 stdio 初始化和 35 个具名工具注册检查通过，没有调用业务工具或读取登录凭据。最终应用打包再次签名后，MCP 签名重新核对通过；摘要与前后签名关系保存在 `mcp-runtime.json`。没有正在运行的旧 MCP 进程。

Windows 安装包和更新已发布，Windows CI 成功；没有声称已在 Windows 真机安装或完成新版双机传输。iOS 未新增发布通道或安装验收，静态站点也未配置独立内容来源。用户此前持续使用收发的真人证据保留，本轮新增指标的真实双机显示仍由后续使用确认。

本机原始证据位于忽略目录 `data/local/full-release/`（0700，回执 0600）；公开文档只保留去敏结果。正式下载回执为远端 `downloads-prepare-9aee8740120a44ea9a7dcdeb01dbba97.json`、`downloads-publish-ab84b84afce74c9aaca5f85241bbf47e.json`，与完整备份同目录保存。

本人授权后的收尾仅更新这三份交付文档，业务源码未变；沿用本轮再次完整通过的 `bun run verify`（145.9 秒），另对最终文档执行 Biome 与 `git diff --check`，均通过。
