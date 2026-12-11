# 免登录网页下载实施记录

用户要求 M3U8、B 站、抖音与磁力下载提供无需登录的网页版；后续明确网站仅适配电脑屏幕，并要求整个页面遵循 Avoid unnecessary secondary labels and descriptions. Let the layout do the explaining.

## 实现

- 新增 `apps/downloads-web`，固定入口 `/downloads/`；安装包入口 `/download/` 保留。页面复用共享 shadcn、主题、字体与中英字典。
- HTTP 处理器只做同源、访客 Cookie、JSON 与附件适配；生命周期和任务规则放在 `assemble-download::web`，协议复用既有下载类型并增加访客 View/Start 样本。
- 访客会话使用独立私有目录、HttpOnly Cookie、开始请求去重和 24 小时清理，不创建账号、不使用桌面钥匙串、不开放既有账户下载记录。公开来源继续经过现有 DNS、重定向、公网来源、媒体校验与无覆盖发布边界。
- 四种来源支持解析与按需选择，任务进度通过 SSE 更新；完成后由浏览器直接保存附件，支持 Range。磁力可暂停、继续和选择文件；视频保留取消及可用的重试操作。退出显式唤醒 SSE 并停止网络与媒体子进程。
- 新网页最小布局宽度 1024px，按六种电脑尺寸验收。移除免登录徽标、重复文件名和只有一项的清晰度选择器，保留必要输入标签、状态、错误及文件保留时限。
- 根据用户提供的 Rhea 示例与 `https://ui.shadcn.com/create?preset=b27HlFy4` 调整页面：采用紧凑的左侧表单、右侧任务列表，页面标题固定为 20px。组合共享 Field、Input Group、Item、Empty 与 Spinner；不把整站的既有主题、字体和组件预设替换为参考站配置。文件名、进度、状态与可用操作放在同一任务行，长名称完整换行。
- 项目规则集中在既有 `AGENTS.md` 和 `PRODUCT.md`，避免维护额外的编辑器规则副本。误建的 Cursor 规则文件已移除。

## 实际页面与下载

Chromium 对隔离服务实测通过：无需账户创建访客任务；实际 M3U8 解析、下载、FFmpeg 合并与校验；SSE 完成更新；保存 MP4 后 ffprobe 读取时长；Range 206 与附件头；刷新后任务保留；第二个浏览器不能读取原浏览器的成品。测试视频由本机合成，不使用正式账号或凭据。

最终按 1024×768、1280×800、1366×768、1440×900、1920×1080、2560×1440 检查，无横向溢出或页面运行异常。早期手机尺寸检查发生在用户更改适配范围之前，不属于最终交付要求。脚本和截图位于 `.artifacts/public-downloads-browser-check.mjs`、`.artifacts/public-downloads-*.png`；测试 MP4 为 `.artifacts/public-downloads-sample.mp4`。

界面补充使用隔离的响应样本检查下载中、完成、磁力暂停、失败重试和长文件名；1024px 下中文深色、英文浅色均无溢出，现有主题与圆角设置继续生效。该检查只验证显示，不替代真实传输验收；脚本为 `.artifacts/public-downloads-layout-check.mjs`。

B 站、抖音与磁力沿用下载核心，网页四种入口和参数提交已有测试；本次没有分别对三个平台的公网来源完成真人验收。需要原平台认证或核心不支持的内容继续返回实际错误。

## 自动化与镜像

- 网页交互及共用契约专项 6 项通过；匿名 HTTP 权限、Cookie、无账户创建和来源边界 2 项通过；访客持久化、隔离、过期清理测试通过。共用 Rust/TypeScript JSON 样本的 Rust 往返检查通过。
- `bun run verify` 全部通过，TypeScript 测试 858 项通过、6 项按既有平台条件跳过；全部 Rust 测试、整仓类型检查、前端构建、Biome、Rust 格式及静态检查通过。Rust 访客核心 4 项（含退出唤醒订阅读者）与 HTTP 2 项均通过。随后页面布局变更另行通过专项 6 项测试、类型检查、前端构建和浏览器检查。
- Docker 前端构建阶段实际完成并输出 `assemble-web-assets:downloads-review`，包含新网页及当前工作区的前端资源。
- 当前 Linux 服务端 Release 构建阶段完成，输出 `assemble-server-build:downloads-review`。完整镜像构建在 Debian 仓库下载 `fontconfig`、`libkeyutils1` 时收到 502，运行层未完成，不能记为镜像成功。没有为此更换包来源或放宽校验。

CodeGraph 连接返回 Transport closed，本次改用实际源码导航和测试核对。未发布正式服务、未推送、未重装本机客户端。隔离预览已退出，临时数据库不作为正式数据使用。

## 2026-12-12 主分支整合

用户要求将全部现有更改提交到远程主分支。待提交源码在最近一次完整验证后没有变化，复用该次 Windows 本机 `bun run verify` 的通过结果：862 项前端与工具测试通过、6 项按条件跳过；1027 项 Rust 测试通过、4 项忽略；整仓类型检查、前端构建、Biome、Rust 格式及静态检查通过。完整镜像运行层的验收仍以上文的 502 记录为准。

本次只整合代码到 `main`，不推送 `production`、打包、部署或替换已安装客户端。
