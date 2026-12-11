// 打包桌面应用：算出版本号，交给 tauri build；在 macOS 上最后用本地证书签一次名。
//
// 版本是 0.1.<提交数>，它也是自动更新认先后的依据。同一个提交在 Mac 和 Windows 上是同一个号，
// 所以一律从这里跑（`bun run build`，持续集成也是），不要直接调 tauri build：那样版本停在配置里
// 的那一个，装出去的应用会把它当成最旧的版本。为什么这样做见 docs/decisions/0015-desktop-auto-update.md。
//
//   bun run build                      发布构建，连哪个服务由 ASSEMBLE_SERVER_ORIGIN 决定
//   bun run build -- --debug --bundles app --config '{"identifier":"…"}'
//                                      破折号后面的原样交给 tauri build
//   bun scripts/release/build-desktop.ts --version
//                                      只打印这个提交会用的版本号
//
// macOS 上应用包有两次签名。第一次在打包的时候：钥匙串里有本地证书，就把它交给 `tauri build`，
// 打包工具生成应用包之后、打 DMG 之前先签好，DMG 里装的才是签过名的应用。第二次是构建之后的
// `bun run sign:mac`：签发布目录里的应用包、assemble-mcp 和浏览器桥接程序。
//
// 不能等构建结束再给应用包补签了事：那时 DMG 已经打好了，里面装的还是没签名的应用
// （2026-12-01 的发布靠手工重制 DMG 才绕过去）。构建之后单独再打一次 DMG 也不行：
// `tauri bundle` 会用原始编译产物重新生成一份没签名的应用包再拿去打包（2026-12-02 实测）。
//
// 自动更新用的签名不在这里：那是发布时的事，见 scripts/release/stage.ts。

import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { buildReceiptIdentity, writeBuildReceipt } from "./build-receipt.ts";
import {
  identitiesNamed,
  LOCAL_IDENTITY,
  targetDirectory,
} from "./sign-mac.ts";

const root = fileURLToPath(new URL("../..", import.meta.url));

type Environment = Record<string, string | undefined>;

/** 这个提交是仓库里的第几个提交：在目标上跑 `git rev-list --count HEAD`。 */
export function commitCount(run: (args: string[]) => string): number {
  const count = Number(run(["rev-list", "--count", "HEAD"]).trim());
  if (!Number.isSafeInteger(count) || count < 1) {
    throw new Error(
      "The commit count must be a positive integer; build from a full Git checkout (fetch-depth: 0)",
    );
  }
  return count;
}

/** 自动更新认的版本号：每次提交加一。 */
export function versionFor(count: number): string {
  return `0.1.${count}`;
}

/**
 * 这次构建用的版本。缺省是算出来的那一个；`ASSEMBLE_BUILD_VERSION` 可以明确指定另一个，
 * 本机的端到端测试要构建两个相邻的版本时用。指定了就不看提交数，所以发布前不要设置它
 * （发布的脚本自己会核对标签与版本，见 scripts/release/publish.ts）。
 */
export function buildVersion(environment: Environment, count: number): string {
  const override = environment.ASSEMBLE_BUILD_VERSION?.trim();
  if (override === undefined || override === "") return versionFor(count);
  if (!/^\d+\.\d+\.\d+$/.test(override)) {
    throw new Error(
      "ASSEMBLE_BUILD_VERSION must be a version like 0.1.431, found something else",
    );
  }
  return override;
}

/**
 * 交给 tauri build 的参数：版本经 `--config` 并进配置，其余原样转交。
 * 给了 `signingIdentity` 时，同一份 `--config` 里还带着 macOS 的签名身份。
 * 加固运行时关掉：和 `bun run sign:mac` 用同一组签名选项，两种方式签出来的包才一个样。
 */
export function buildArguments(
  version: string,
  forwarded: readonly string[],
  signingIdentity?: string,
): string[] {
  const config =
    signingIdentity === undefined
      ? { version }
      : {
          version,
          bundle: { macOS: { signingIdentity, hardenedRuntime: false } },
        };
  return [
    "x",
    "tauri",
    "build",
    ...(forwarded.includes("--debug")
      ? ["--config", "src-tauri/tauri.dev.conf.json"]
      : []),
    "--config",
    JSON.stringify(config),
    ...forwarded,
  ];
}

/**
 * 钥匙串里那张本地证书能不能用来在打包时签名。签名身份清单里一行长这样：
 *   2) 9756FFD1… "Assemble Local Signing" (CSSMERR_TP_NOT_TRUSTED)
 * 有两个同名身份时 codesign 无从选择，这里当作没有：随后的签名脚本会报出来。
 */
export function localSigningIdentity(listing: string): string | undefined {
  return identitiesNamed(listing, LOCAL_IDENTITY) === 1
    ? LOCAL_IDENTITY
    : undefined;
}

function capture(program: string, args: string[]): string {
  const result = spawnSync(program, args, {
    cwd: root,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "inherit"],
  });
  if (result.status !== 0 || typeof result.stdout !== "string") {
    throw new Error(`${program} ${args.join(" ")} failed (${result.status})`);
  }
  return result.stdout;
}

function runGit(args: string[]): string {
  return capture("git", args);
}

if (import.meta.main) {
  const args = process.argv.slice(2);
  const version = buildVersion(process.env, commitCount(runGit));
  if (args[0] === "--version") {
    console.log(version);
    process.exit(0);
  }
  const forwarded = args[0] === "--" ? args.slice(1) : args;
  const commit = runGit(["rev-parse", "HEAD"]).trim();
  const receipt = buildReceiptIdentity({
    commit,
    version,
    environment: process.env,
    forwarded,
    platform: process.platform,
    arch: process.arch,
  });
  // 界面构建（vite）读的是这个环境变量：配置文件里的版本不是这次真正装进应用的那一个。
  const environment = {
    ...process.env,
    ASSEMBLE_BUILD_VERSION: version,
    ASSEMBLE_BUILD_COMMIT: commit,
    ...(receipt ? { ASSEMBLE_SERVER_ORIGIN: receipt.serverOrigin } : {}),
  };
  // 钥匙串里有本地证书才把它交给打包工具；没有就照旧，签名脚本随后会说一声跳过。
  // 调试构建不进发布目录，不需要签。
  const signingIdentity =
    process.platform === "darwin" && !forwarded.includes("--debug")
      ? localSigningIdentity(
          capture("security", ["find-identity", "-p", "codesigning"]),
        )
      : undefined;
  const build = spawnSync(
    "bun",
    buildArguments(version, forwarded, signingIdentity),
    {
      cwd: join(root, "apps/desktop"),
      stdio: "inherit",
      env: environment,
    },
  );
  if (build.status !== 0) process.exit(build.status ?? 1);
  // 签名脚本只认发布目录里的应用包；调试构建在别处，没有什么可签，不去动上一次的发布构建。
  if (forwarded.includes("--debug")) process.exit(0);
  const sign = spawnSync("bun", ["run", "sign:mac"], {
    cwd: root,
    stdio: "inherit",
    env: environment,
  });
  if (sign.status !== 0) process.exit(sign.status ?? 1);
  if (receipt) {
    await writeBuildReceipt({
      ...receipt,
      directory: join(
        targetDirectory(),
        "release/bundle",
        receipt.platform === "windows-x86_64" ? "nsis" : "dmg",
      ),
    });
  }
}
