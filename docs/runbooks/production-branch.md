# 生产分支与构建

2026-12-11 用户要求日常只推送代码，仅推送生产分支时运行 GitHub Actions。`main` 继续作为默认开发分支，`production` 是明确选择构建版本的分支。

| 操作                       | 自动行为                             |
| -------------------------- | ------------------------------------ |
| 推送 `main` 或其他开发分支 | 保存代码，不启动 Actions             |
| 创建／更新 PR、推送标签    | 不启动 Actions                       |
| 推送 `production`          | 双平台验证、服务端镜像、双平台安装包 |

三个工作流均只配置 `push.branches: [production]`，不保留会绕过分支选择的 PR、标签或手动触发。分支筛选规则见 [GitHub 官方说明](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax#onpushbranchestagsbranches-ignoretags-ignore)。安装包来自 `bun run build`，保存在 Actions 产物中；不自动生成 GitHub Release、替换正式服务或安装到本机。带验签的正式桌面更新仍由发布 Mac 手动执行 `bun run release:publish`。

## 日常开发

在 `main` 或自己的开发分支完成代码、测试和提交，正常 `git push`。不再需要在每个开发提交上添加 `[skip ci]` 才避免构建。

## 选择生产版本

确认目标提交完整、干净且已验证后，将其推到 `production`。例如本机 `main` 已是要构建的版本：

```sh
git fetch origin
git push origin main:production
```

这不会把工作区未提交的代码带进生产分支。生产分支只正常快进，不使用强制推送；如果提示分叉，先在独立检出中整合、验证，不覆盖已有生产历史。

推送后核对[三个流程](https://github.com/puzzle-fuzzy/Assemble/actions)：验证的 macOS、Windows（含 Mac 上的 iOS 核心测试）、服务端镜像和两个平台的安装包均需分别查看。未通过不代表可发布，签名发布的预检仍逐一核对同一提交的结果和 Windows 产物。首次建立分支也会触发这一轮构建，历史提交中的 `[skip ci]` 属于当时的临时安排。
