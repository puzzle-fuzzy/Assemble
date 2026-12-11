# 正式白色与开发红色图标

## 用户确认与实现

用户于 2026-12-11 确认 21 个全亮圆点为桌面、网页和手机的统一图标，并要求开发红色、正式白色。继续使用透明的桌面/网页符号，手机沿用不透明深色底图。此前被否定的彩色字母与几何设计稿不恢复。

- `packages/display/src/brand.ts` 是圆点几何、颜色和网页文件名的唯一来源。正式 `#FFFFFF`，开发 `#EF4444`；两者均为相同的 21 个圆点。
- `bun run icons` 生成正式桌面尺寸与 `icons/development/` 红色资源，以及 iOS 的 `AppIcon` 和 `AppIconDev`。iOS 工程按 Debug/Release 自动选取。
- 桌面 Debug 的 Windows EXE 资源、窗口默认图标与托盘使用红色；Release 使用白色。普通开发命令和 `bun run build -- --debug` 同时带入红色打包配置，覆盖 macOS ICNS 等容器资源。macOS 开发托盘关闭模板着色，确保保留红色；正式版沿用系统模板外观适配。[Tauri 图标说明](https://v2.tauri.app/develop/icons/)、[Windows 资源配置](https://docs.rs/tauri-build/2.7.6/tauri_build/struct.WindowsAttributes.html)。
- 桌面浏览器预览、管理端、影视站、下载页、快传的共享 Vite 插件，在开发服务选红色、正式构建选白色；身份页由 Rust Debug/Release 选择。颜色依据构建环境，与服务地址无关。
- 红、白 favicon 使用不同文件名；开发服务禁用缓存。身份页只增加同源图标所需的 `img-src 'self'`，仍保留哈希样式、禁止脚本、禁止框架嵌入及原有表单来源限制。图标路由是内嵌白名单资源，保留 ETag、`nosniff`、同源资源策略，不设置 Cookie。

## 验证

已完成针对性验证：图标几何/颜色及桌面/iOS 构建选择检查、网页真实开发 HTTP 请求与正式构建、桌面内嵌 PNG 颜色测试、Rust 图标 HTTP 回归；全仓 TypeScript 类型检查和全部前端构建通过。完整验证与实际重启结果见后续记录。本地证据位于 `.artifacts/environment-icons-*.log`。

本机为 Windows；iOS 工程配置和图标资源可以核验，Xcode 编译、Mac Dock/托盘和 iOS 真机效果仍需对应平台验收。没有替换正式安装包或部署正式服务器。
