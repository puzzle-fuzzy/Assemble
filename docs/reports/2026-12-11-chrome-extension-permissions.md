# Chrome 扩展加载、自动划词与目录更名

2026-12-11 用户反馈扩展加载后记录 `You need to request host permissions in the manifest file in order to be notified about requests from the webRequest API.`，并明确目前仅适配 Google Chrome，应用文件夹应名为 `chrome-extension`。

## 实现

- 应用迁至 `apps/chrome-extension`，包名改为 `@assemble/chrome-extension`。同步 Bun 工作区与锁文件、协议样本位置、翻译检查、宿主安装脚本、Chrome 验证脚本、镜像构建上下文和文档。既有 `browser:*` 命令保持可用。
- `webRequest` 改为可选 API，在点击「检测播放中的视频」时才申请。首次未授权加载时没有网络监听；已有授权时在 worker 顶层同步恢复监听，保留后台休眠后的首条请求。该按钮用于发现播放后才产生的视频/M3U8 请求，原「网络捕获」名称按用户反馈改为实际用途。
- 用户明确要求不再每页开启划词，因此 HTTP(S) 网站权限改为安装时声明，静态脚本自动在获授权的顶层网页运行，安装、更新或浏览器启动时也会补齐已打开的网页。该调整扩大了脚本运行范围，已同步隐私与商店材料；选区只在本页临时处理，点击保存后才发送，不读取输入框或密码框。
- 用户要求去掉浮层关闭按钮并改用图标：只保留 Lucide 备忘录图标，图形 18px、按钮 32px、对称留白，触摸输入至少 44px。保留悬停名称、键盘焦点、保存反馈与 Esc 收起；扩展重载时替换旧浮层。图标在构建时提取，不把 React 运行时带入划词脚本。
- 权限撤销时立即停止监听、关闭捕获，并收回可选网络 API；异步权限旧回执不能重新启用监听。固定扩展 ID、原生宿主标识和数据契约未变。
- 已构建的加载目录为 `apps/chrome-extension/dist`。旧开发条目指向原目录，需移除旧条目后加载新目录；未操作日常 Chrome 的扩展安装或用户账户。

## 验证与边界

- 独立检出中的 36 项扩展及翻译相关测试通过，最新图标版本的全工作区类型检查、Biome 和扩展生产构建通过；Rust 浏览器协议的两项测试通过。
- 独立真实 Chrome 配置验证未授权加载、已打开与新网页自动划词、图标与无障碍名称、单一保存按钮、编辑框排除、Esc 收起、旧浮层替换、页面检测与未安装宿主的错误提示，清单与运行时错误列表均为空。
- 已授权测试副本强制停止后台后，首条媒体请求自行唤醒 worker 并被捕获；测试副本的额外权限不进入交付清单或日常 Chrome。
- 提交范围在基于 `e135c1f` 的独立检出中完成 `bun run verify`：格式、共享页面产物、全部类型检查、851 项界面/工具测试（6 项平台跳过）、前端构建、Rust 格式、全部目标 Clippy、Windows 规则检查与全部 Rust 测试通过，用时 1014.8 秒。首次并行运行遇到 Windows 链接器退出码 `0xc000012d`，以 `CARGO_BUILD_JOBS=1` 重跑通过。最新图标调整后另行完成全工作区类型检查、Biome、扩展测试、构建和两种 Chrome 检查。未将共享工作区的下载站并行修改纳入本次提交。
- 目录迁移版本的真实镜像构建工作区安装、前端构建与 Linux 服务端编译阶段通过（首次编译阶段 115 秒）；单独 `--target build` 的完整构建与镜像导出也已通过，产物为本机 `assemble:chrome-extension-build-check`。完整运行时镜像的系统依赖下载未完成，已停止该检查；不视为完整运行时镜像通过，也没有部署服务端。

Chrome 的 [webRequest 权限要求](https://developer.chrome.com/docs/extensions/reference/api/webRequest)和[后台事件注册要求](https://developer.chrome.com/docs/extensions/develop/concepts/service-workers/events)共同决定该实现：既要避免未授权注册，也要保证有授权的后台在启动时同步注册，不能只把监听延迟到异步权限查询之后。
