# 正式白色与开发红色图标

## 用户确认与实现

用户于 2026-12-11 确认 21 个全亮圆点为桌面、网页和手机的统一图标，并要求开发红色、正式白色。继续使用透明的桌面/网页符号，手机沿用不透明深色底图。此前被否定的彩色字母与几何设计稿不恢复。

- `packages/display/src/brand.ts` 是圆点几何、颜色和网页文件名的唯一来源。正式 `#FFFFFF`，开发 `#EF4444`；两者均为相同的 21 个圆点。
- `bun run icons` 生成正式桌面尺寸与 `icons/development/` 红色资源，以及 iOS 的 `AppIcon` 和 `AppIconDev`。iOS 工程按 Debug/Release 自动选取。
- 桌面 Debug 的 Windows EXE 资源、窗口默认图标与托盘使用红色；Release 使用白色。普通开发命令和 `bun run build -- --debug` 同时带入红色打包配置，覆盖 macOS ICNS 等容器资源。macOS 开发托盘关闭模板着色，确保保留红色；正式版沿用系统模板外观适配。[Tauri 图标说明](https://v2.tauri.app/develop/icons/)、[Windows 资源配置](https://docs.rs/tauri-build/2.7.6/tauri_build/struct.WindowsAttributes.html)。
- 桌面浏览器预览、管理端、影视站、下载页、快传的共享 Vite 插件，在开发服务选红色、正式构建选白色；身份页由 Rust Debug/Release 选择。颜色依据构建环境，与服务地址无关。
- 红、白 favicon 使用不同文件名；开发服务禁用缓存。身份页只增加同源图标所需的 `img-src 'self'`，仍保留哈希样式、禁止脚本、禁止框架嵌入及原有表单来源限制。图标路由是内嵌白名单资源，保留 ETag、`nosniff`、同源资源策略，不设置 Cookie。

## 自动化验证

- `bun run icons` 成功生成两套桌面与手机资源。PNG 实际解码确认桌面白/红两套透明轮廓一致；iOS 为 1024×1024 RGB 不透明图。
- 图标相关 Bun 测试 11 项通过，涵盖 21 个圆点、环境配置、实际 Vite 开发 HTTP 与正式构建；桌面内嵌 PNG 和服务端图标 HTTP 的 3 项 Rust 测试通过。
- 最终 `bun run verify` 全部通过，用时 281.4 秒：Biome、服务端共享产物一致性、全仓类型检查、前端测试（840 通过、6 跳过、0 失败）、全部前端构建、Rust 格式、工作区与 Windows 静态检查、全部默认 Rust 测试。日志为 `.artifacts/environment-icons-verify-final.log`。

## 本地实际启动

- 已重启本地开发桌面和隔离的本地服务端。原生窗口有有效句柄且响应正常，连接 `127.0.0.1:8787`；健康检查返回 200。没有替换已安装的正式应用。
- 从本次编译的 Windows EXE 提取 32×32 图标，84 个不透明像素全部为红色色调；窗口及托盘内嵌资源另经实际 PNG 解码测试。证据为 `.artifacts/environment-icons-native-launch.json`。
- `127.0.0.1:1430` 开发页实际引用红色 SVG，返回 21 个圆点与 `no-store`；本地 Rust 登录页也实际引用红色 SVG，不设置图标 Cookie。
- 本地服务端托管的正式前端构建中，`/admin/`、`/movies/`、`/download/`、`/quick/` 的白色图标均以 `image/svg+xml` 返回 200，均为 21 个圆点。构建后的桌面 HTML 同样引用白色图标。证据为 `.artifacts/environment-icons-web-assets.json`。

本机为 Windows；iOS 工程配置和图标资源可以核验，Xcode 编译、Mac Dock/托盘和 iOS 真机效果仍需对应平台验收。正式安装包和线上网页会随正常发布更新，本次没有发布安装包或部署正式服务器。
