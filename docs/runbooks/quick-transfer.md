# 网页快传

源码入口 `/quick/`，无需注册或登录。是否已正式发布以[实施记录](../reports/2026-12-11-web-quick-transfer.md)为准。

## 使用

1. 发送方打开 `/quick/`，选择或拖入一个文件，复制接收链接或展示二维码。
2. 接收方打开链接，或者在快传首页粘贴链接，确认文件后选择“接收并保存”。电脑 Chrome/Edge 可选择新的保存文件名并流式写入；目标已有内容会拒绝覆盖。没有系统保存 API 的浏览器最多接收 128 MiB，完成后点击“保存文件”。
3. 保持双方页面打开，查看真实连接路径、进度和速度。完成后可继续发送；任一方结束、刷新或关闭页面都会结束本次房间，重新发送需创建新链接。

邀请十分钟内只能认领一次，转发链接等于交出接收资格。接收方拒绝时不会传文件内容。直连失效后会自动切换加密中转，并从头重发当前文件一次；重开页面后的续传尚未实现。

## 网络与配置

`apps/quick-transfer-web` 复用共享 shadcn 组件、字体、主题与语言菜单，中英字典已登记。Rust 规则在 `crates/assemble-quick-transfer`，HTTP 适配在 `apps/server/src/quick_transfer.rs`，协议在 `assemble-protocol::quick_transfer`。

| 配置                            | 默认值                          | 用途                                                                                |
| ------------------------------- | ------------------------------- | ----------------------------------------------------------------------------------- |
| `ASSEMBLE_QUICK_WEB_ASSETS_DIR` | `apps/quick-transfer-web/dist`  | 网页静态产物；正式镜像内为 `/usr/share/assemble/quick`                              |
| `ASSEMBLE_QUICK_STUN_URLS`      | `stun:stun.cloudflare.com:3478` | 至多四个逗号分隔的 `stun:`/`stuns:` 地址，不能包含凭据、路径或查询；设为 `off` 关闭 |
| `ASSEMBLE_PUBLIC_ORIGIN`        | 既有必填配置                    | 快传请求必须来自这个来源，反向代理不应改写浏览器 Origin                             |

网页与 API 同源发布，使用现有 HTTPS 443；不需要增开 TURN、UDP 或 WebSocket 端口。API 单请求上限 600 KiB，长轮询最长二十秒，响应包含 `no-store`、`no-referrer` 与 `X-Accel-Buffering: no`。代理请求体上限和读取超时须容纳这些现有 HTTP 请求。STUN 不可达时仍可使用 HTTPS 中转。

同一局域网可能经 WebRTC 直连，跨网络也可能直连；路由器隔离、企业策略、VPN、对称 NAT 或 UDP 封锁可能改走中转。页面显示通道实际状态，不承诺每种网络均能打洞。浏览器访问需 HTTPS，回环 `http://127.0.0.1` 仅用于本机开发；直接访问局域网 HTTP IP 不满足安全上下文要求。

服务端 Cookie 不返回 JSON，不向日志输出邀请密钥、文件名、正文、协商原文或完整请求体。诊断只记录固定错误分类。保留代理现有隐私规则，勿把含 fragment 的完整接收链接写入工单或截图。

## 开发与验证

```powershell
bun install --frozen-lockfile
bun run quick:build
cargo build -p assemble-server --example quick-transfer-preview -j 2
bun run quick:e2e
```

最后一步自动启动一次性服务和两个独立 Chrome 上下文，不读取已有浏览器资料、不创建正式账户；产物在忽略目录 `.artifacts/2026-12-11-quick-transfer/browser-*`。测试的保存选择器使用浏览器私有 OPFS 文件句柄替身，不能替代真人系统保存对话框验收。

手动本机预览可运行 `cargo run -p assemble-server --example quick-transfer-preview`，打开打印的回环地址加 `/quick/`，按回车停止。示例使用临时数据库和空账户集，禁用外部 STUN；不能作为另一台设备的局域网入口。

前端热更新：服务端的 `ASSEMBLE_PUBLIC_ORIGIN` 明确设为 `http://127.0.0.1:1424`，监听 `127.0.0.1:8787`，再运行 `bun run quick:dev`。开发代理保留原始 Origin，不绕过同源校验。整仓检查仍是 `bun run verify`。

正式镜像按[部署手册](deploy.md)构建、用现有通道送往服务器。没有新增迁移，但仍按既有升级流程保护正式数据；重启会结束进程内匿名房间，提前让活跃传输完成。部署后再用真实两台设备分别验同 Wi-Fi、跨运营商网络和直连失败的中转路径，不把本机双上下文测试记成公网验收。
