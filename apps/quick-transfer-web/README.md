# 网页快传

无需登录的独立 `/quick/` 页面：文件和协商信息经页面密钥加密，优先 WebRTC 直连，失败时使用本站 HTTPS 中转。共享外观、中英字典与基础组件来自 `packages/display`、`packages/ui`。

根目录运行 `bun run quick:build` 构建；`bun run quick:dev` 启动开发页面。网络配置、同源开发方式、浏览器保存边界、一次性真实浏览器验收见[快传手册](../../docs/runbooks/quick-transfer.md)，设计边界见[决策 0023](../../docs/decisions/0023-anonymous-web-quick-transfer.md)。
