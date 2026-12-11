# Assemble Chrome 扩展

在 Chrome 将选中的网页文字保存到 Assemble 私有备忘录，也可以发现视频与 M3U8 并交给本机下载队列。

## 构建和加载

在仓库根目录运行：

```powershell
bun install --frozen-lockfile
bun run browser:build
bun run browser:host
```

打开 Chrome 的 `chrome://extensions`，启用开发者模式，选择“加载已解压的扩展程序”，选中 `apps/chrome-extension/dist`。打包分发时仅压缩这个目录内的文件；不要把源码、原生宿主配置或浏览器测试资料打进 ZIP。

2026-12-11 按用户要求将应用目录从 `apps/browser-extension` 改为 `apps/chrome-extension`，目前仅适配 Google Chrome；包名、工作区、镜像构建上下文、协议样本及文档引用一并调整。已有开发加载项仍记着旧目录和旧版网络权限，先移除旧条目，再选择新目录加载，清理旧授权和错误记录。固定扩展 ID 与原生宿主名称未变，不需要因更名重装本机连接组件。

当前未上架 Chrome 应用商店。开发版固定扩展 ID 为 `mbdcafmapadhggadghdibebbgfpldhge`；清单中的 `key` 是公开密钥。以后上架若分配了不同 ID，必须同步原生宿主的精确允许列表。

## 连接本机 Assemble

需要配套版本的 Assemble 桌面程序与原生宿主。网页摘录使用桌面程序当前登录的账户。视频下载另需本机 FFmpeg 和 ffprobe，发现方式见[网络下载说明](../../docs/runbooks/network-downloads.md)。

从当前源码构建配套桌面程序时，先完成前端构建，再指定服务来源（构建不会安装或启动客户端）：

```powershell
bun run build:frontend
$env:ASSEMBLE_SERVER_ORIGIN='https://as.yxswy.com'
cargo build --release -p assemble-desktop --bin assemble-desktop
```

产物为 `target/release/assemble-desktop[.exe]`。正式安装包另由现有 Tauri 发布流程生成；这里的开发插件不会自动替换桌面客户端。

先检查将要登记的路径，再显式安装连接组件：

```powershell
bun run browser:install --desktop 'C:\绝对路径\Assemble.exe' --dry-run
bun run browser:install --desktop 'C:\绝对路径\Assemble.exe'
```

路径替换为本机更新后客户端的真实可执行文件。macOS 对应 `.app/Contents/MacOS/` 内的可执行文件。安装器默认复制 `target/release/assemble-browser-host[.exe]`；可用 `--host` 指定已构建的宿主绝对路径。独立开发应用标识必须追加相同的 `--app-id`，默认是 `com.puzzlefuzzy.assemble`。

安装器只登记当前用户：Windows 写入 `HKCU\Software\Google\Chrome\NativeMessagingHosts\com.puzzlefuzzy.assemble`，macOS 写入用户 Chrome 的 `NativeMessagingHosts` 目录。宿主与非敏感路径配置保存在用户的 `Assemble/BrowserConnector/<程序摘要>` 目录；配置不含连接令牌。构建和普通自动测试不会登记这些设置。

关闭并重新打开插件后，点击下载即可连接；客户端未启动时，宿主尝试打开所配置的程序。下载任务由桌面进程统一拥有，浏览器关闭不会取消已经加入的任务。

## 保存网页文字

1. 在 HTTP 或 HTTPS 网页上选中文字，直接点击选区旁的「保存到备忘录」，或使用同名右键菜单。
2. 等待扩展显示保存结果。尚未登录时，在 Assemble 桌面端登录后再保存。
3. 回到桌面的「备忘录」，进入页面或点击刷新，下次打开也能读到该摘录。

正文保留选区的纯文本和换行，标题取自选区的第一行。选区来自普通网页文字，编辑框与密码框不会送去保存。按用户 2026-12-11 的要求，划词工具自动在有权限的 HTTP(S) 顶层网页运行，不再需要每页开启；安装、更新或浏览器启动时也会补齐已打开的网页。浮层只有备忘录图标按钮，悬停显示「保存到备忘录」，取消选中或按 Esc 收起。经过原生宿主，桌面端用既有备忘录接口保存到登录账户，现有[备忘录规则](../../docs/runbooks/memos.md)适用。

## 下载网页视频

1. 打开视频网页，点击 Chrome 工具栏上的 Assemble 图标。
2. 列表显示网页可见的视频来源、M3U8 与抖音单视频页；点击对应的“下载”。
3. 未找到时，点击“检测播放中的视频”，授权视频检测 API，再播放视频或刷新同一网站的页面。这会查找播放时才发出的媒体请求；插件只保存主动启用的标签页资源。点击“停止检测”可停止，Chrome 扩展详情可调整网站访问权限。
4. 桌面网络下载页显示真实进度、取消、失败重试和已完成文件。插件的“已加入”表示任务已进入队列，不表示已经完成。

插件复用共享 shadcn 控件和本机语言、外观选择，提供简体中文与 English。列表只显示标题、类型和来源主机，不展示可能带签名的完整来源地址。

2026-12-11 修复加载即出现网站权限错误：`webRequest` 为可选权限，点击视频检测时才申请；HTTP(S) 网站权限用于自动划词。未授权网络 API 时不注册网络监听；已授权的后台在启动时同步恢复监听，确保休眠后的第一条媒体请求仍可唤醒捕获。撤销网站授权时停止捕获并收回可选网络 API。自动划词只在本页内临时处理选区，点击保存后才发送摘录。

## 支持与限制

支持点播 M3U8、公开抖音单视频地址、可直接访问的 MP4/MOV/M4V/WebM。浏览器选中 M3U8 主清单时使用最高带宽版本，桌面新建弹窗仍可自行选择画质。视频以不转码方式封装为 MP4，编码不兼容时明确失败。

不读取浏览器 Cookie 或账户密码。需要私人登录 Cookie、DRM、SAMPLE-AES、直播和独立 DASH 音画合并的来源不支持。`blob:` 不是可下载的网络地址；底层请求如果是受支持的 HTTP(S) 资源，可通过主动网络捕获发现。受保护的 Chrome 页面不允许检测。主页面扫描不直接读取跨站 iframe 内容；启用捕获后可发现该标签请求到的受支持资源。

完整数据说明见[隐私说明](PRIVACY.md)，商店准备材料见[CHROMEWEBSTORE.md](CHROMEWEBSTORE.md)。Windows 的真实原生链路已单独验证；macOS 仍需真机验收。

## 验证

```powershell
bun run verify
cargo test -p assemble-download real_media_pipeline -- --ignored
```

Windows 真实 Chrome 测试使用独立临时资料，不操作日常 Chrome：

```powershell
bun run browser:build
cargo build -p assemble-desktop --bin assemble-browser-host
cargo build -p assemble-download --example browser-smoke
bun scripts/browser-extension/chrome-smoke.ts --native
```

`bun scripts/browser-extension/chrome-smoke.ts --capture-permissions` 在独立测试副本中模拟已授权状态，强制停止后台后验证第一条媒体请求的捕获；测试副本的权限不会写回交付清单或日常 Chrome。两种非原生测试同时检查 Chrome 的清单与运行时错误列表。

该测试仅创建独有名称的临时原生宿主登记与系统凭据项，实际下载公开测试视频，退出时删除所创建的登记与凭据；截图和下载产物留在忽略目录 `.artifacts/browser-tests/`。追加 `--release-host` 可改验发布构建的宿主；不带 `--native` 时验证发现来源与未安装连接组件的错误提示。

移除组件时，在 Chrome 移除扩展；Windows 删除上面精确命名的当前用户注册表项，macOS 删除对应的 `com.puzzlefuzzy.assemble.json`，再删除本用户的 `Assemble/BrowserConnector` 目录。不会删除下载文件与桌面历史。
