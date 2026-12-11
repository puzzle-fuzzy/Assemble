# 备忘录对话界面

2026-12-11，用户要求将备忘录表格改成对话列表，正文像消息一样发送，底部保留输入框，并参考 shadcn AI Elements 的 Suggestion、Prompt Input、Message。

## 实现

- 使用官方 Nova `Message`、`Bubble` 与已有 `InputGroup`，右侧显示完整纯文本气泡，下面是时间、复制、编辑及更多操作。没有引入模型调用或自动回复。
- 输入框固定在窗口底部，Enter 发送，Shift+Enter 换行；检查组合输入事件和 Safari 的 229 键码，避免确认候选词时发送。长文本输入框自动增高到上限后内部滚动。
- 新记录取首个非空行生成标题，保留完整原文；编辑回填同一个输入框并保留旧标题。失败不清空草稿，未变更输入的创建重试沿用请求键，冲突不覆盖远端版本。
- 最近十条逐条读取完整正文，每批最多四个并行请求；更早记录向上加载并保持阅读位置。单条失败显示重试，不以摘要代替原文。
- 详情和删除确认仍是居中弹窗；复制仍只向 Rust 传记录标识。账户切换与卸载取消请求、移除草稿，响应契约、账户隔离、服务端存储及迁移均未改变。
- 中英文文案、使用手册同步更新；未添加无实际业务用途的建议词条。

## 验证

- 针对性测试 9 项通过，覆盖正文和空白保存、请求键重试、版本冲突、历史与搜索、语言切换、账户切换、迟到响应、组合输入以及 UTF-16 标题边界。
- 全项目 TypeScript/脚本测试 817 项通过，6 项按平台跳过；全项目类型检查通过。
- 生产前端构建通过；另存于 `.artifacts/memo-conversation-frontend`，未将预览测试入口加入生产产物。
- 使用本机已有 Chromium 对示例数据验证实际 React 页面：深浅主题、1480×920 与 760×650 窗口、Enter 发送、回填编辑、底部输入框及横向溢出检查通过，页面没有未处理异常。预览不读取正式备忘录。
- `bun run verify` 已通过格式、共享页面产物、类型检查、界面测试、全部前端构建、Rust 格式、工作区 Clippy 与 Windows 目标静态检查。最后的 Rust 测试编译失败：Windows 无法映射基础库文件，报告页面文件不足（错误 1455），随后出现编译器内部错误与缺少 rlib 的连带诊断。`cargo test --workspace --no-fail-fast -j 1` 重试持续等待其他构建释放目录锁，已停止本次重试；完整验证未通过。
- 本次没有重装本机客户端，也没有发布正式更新。

浏览器截图保存在本机 `.artifacts/memo-conversation-dark.png`、`memo-conversation-light.png`、`memo-conversation-narrow.png`。完整验证日志为 `.artifacts/memo-conversation-verify.log`，单任务重试日志为 `.artifacts/memo-rust-test-serial.log`。
