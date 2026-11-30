// 发布前先核对同一提交的三条 CI 和安装包回执，再构建、签名与发送。
// release:check 只做独立预检；这里缺省仍送服务器校验，--apply 才发布。
// 签名私钥始终只留在发布用 Mac，不能由回执或 CI 代替验签。

import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { PRODUCTION_ORIGIN } from "./build-info.mts";
import { validateWindowsReceipt } from "./build-receipt.ts";
import {
  appendLedger,
  createLedger,
  ledgerSummary,
  type ReleaseLedger,
} from "./ledger.ts";
import {
  assertPreflight,
  assertSourceUnchanged,
  collectPreflight,
  type PreflightReport,
} from "./preflight.ts";
import { LOCAL_IDENTITY, targetDirectory } from "./sign-mac.ts";
import { artifactNames, signingIdentity, stage } from "./stage.ts";

const root = fileURLToPath(new URL("../..", import.meta.url));
const WINDOWS_ARTIFACT = "assemble-windows-x64";

function exec(
  program: string,
  args: string[],
  environment: NodeJS.ProcessEnv = process.env,
): void {
  const result = spawnSync(program, args, {
    cwd: root,
    env: environment,
    stdio: "inherit",
  });
  if (result.status !== 0)
    throw new Error(`${program} ${args[0]} failed (${result.status})`);
}

/** gh 的错误正文不透出也不进账本，避免把来源或账户诊断混入回执。 */
function capture(program: string, args: string[]): string {
  const result = spawnSync(program, args, {
    cwd: root,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
    timeout: 120_000,
    maxBuffer: 2 * 1024 * 1024,
    windowsHide: true,
  });
  if (result.status !== 0 || typeof result.stdout !== "string")
    throw new Error(`${program} ${args[0]} failed`);
  return result.stdout;
}

/** 本地证书缺失时签名脚本会跳过，所以发布前还要核对身份和完整性。 */
export function assertLocallySigned(bundle: string): void {
  const identity = signingIdentity(bundle);
  if (identity !== LOCAL_IDENTITY) {
    throw new Error(
      `${bundle} 不是用"${LOCAL_IDENTITY}"签的（现在是${identity === null ? "临时签名或者没签" : `"${identity}"`}）。` +
        "更新之后系统就不认得它，会再问一次钥匙串。证书的做法见 docs/runbooks/verify-macos-launch.md。",
    );
  }
  const verify = spawnSync(
    "/usr/bin/codesign",
    ["--verify", "--strict", bundle],
    {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    },
  );
  if (verify.status !== 0) throw new Error(`${bundle} 的签名不完整`);
}

export interface ReleaseCheckOptions {
  root?: string;
  run?: (program: string, args: string[]) => string;
  inspect?: (root: string) => PreflightReport;
  save?: (record: ReleaseLedger) => string;
}

export interface PreparedRelease {
  ledger: ReleaseLedger;
  windows: string;
  receiptPath: string;
  close: () => void;
}

/** 独立预检只下载到临时目录，不构建、不签名、不连接 SSH。 */
export async function checkRelease(
  options: ReleaseCheckOptions = {},
): Promise<PreparedRelease> {
  const checkout = options.root ?? root;
  const run = options.run ?? capture;
  const save = options.save ?? appendLedger;
  const report = options.inspect
    ? options.inspect(checkout)
    : collectPreflight({ root: checkout, run });
  const ledger = createLedger(report);
  let receiptPath = save(ledger);
  let download: string | undefined;
  try {
    assertPreflight(report);
    const installer = report.checks.find(
      (check) => check.workflow === "release.yml",
    )?.run;
    if (!installer) throw new Error("RELEASE_INSTALLER_RUN_MISSING");
    download = mkdtempSync(join(tmpdir(), "assemble-release-"));
    run("gh", [
      "run",
      "download",
      String(installer.id),
      "--repo",
      `github.com/${report.source.repository}`,
      "--name",
      WINDOWS_ARTIFACT,
      "--dir",
      download,
    ]);
    const directory = join(download, "nsis");
    ledger.windowsArtifact = await validateWindowsReceipt(directory, {
      commit: report.source.commit,
      version: report.source.version,
      serverOrigin: PRODUCTION_ORIGIN,
      runId: installer.id,
      runAttempt: installer.attempt,
    });
    assertSourceUnchanged(checkout, report, run);
    ledger.phase = "windows_verified";
    ledger.recordedAt = new Date().toISOString();
    receiptPath = save(ledger);
    const directoryToClean = download;
    return {
      ledger,
      windows: join(
        directory,
        artifactNames(report.source.version)["windows-x86_64"],
      ),
      receiptPath,
      close: () => rmSync(directoryToClean, { recursive: true, force: true }),
    };
  } catch (error) {
    ledger.phase = "failed";
    ledger.recordedAt = new Date().toISOString();
    ledger.failureCode = report.ready
      ? "INSTALLER_VERIFICATION_FAILED"
      : "PREFLIGHT_BLOCKED";
    try {
      receiptPath = save(ledger);
    } finally {
      if (download) rmSync(download, { recursive: true, force: true });
    }
    const code =
      error instanceof Error && /^[A-Z_]+$/.test(error.message)
        ? error.message
        : "RELEASE_CHECK_BLOCKED";
    throw new Error(
      `${code}\n${ledgerSummary(ledger)}\n版本回执：${receiptPath}`,
    );
  }
}

interface PublishOperations {
  build: () => void;
  assertSigned: (bundle: string) => void;
  stage: typeof stage;
  push: (directory: string, apply: boolean) => void;
}

/** 发布始终经过同一个预检入口；测试替换副作用，不接触签名钥匙。 */
export async function publishRelease(
  apply: boolean,
  options: ReleaseCheckOptions & { operations?: PublishOperations } = {},
): Promise<void> {
  const checkout = options.root ?? root;
  const run = options.run ?? capture;
  const save = options.save ?? appendLedger;
  const prepared = await checkRelease(options);
  const { ledger, windows } = prepared;
  const { version, commit } = ledger.preflight.source;
  const operations: PublishOperations = options.operations ?? {
    build: () =>
      exec("bun", ["run", "build"], {
        ...process.env,
        ASSEMBLE_SERVER_ORIGIN: PRODUCTION_ORIGIN,
        ASSEMBLE_BUILD_CHANNEL: "stable",
        ASSEMBLE_BUILD_COMMIT: commit,
        ASSEMBLE_BUILD_VERSION: "",
      }),
    assertSigned: assertLocallySigned,
    stage,
    push: (directory, shouldApply) =>
      exec("deploy/push-update.sh", [
        directory,
        ...(shouldApply ? ["--apply"] : []),
      ]),
  };
  let failureCode = "SOURCE_CHANGED";
  const recheck = () => {
    const fresh = options.inspect
      ? options.inspect(checkout)
      : collectPreflight({ root: checkout, run });
    const installer = (report: PreflightReport) =>
      report.checks.find((check) => check.workflow === "release.yml");
    const before = installer(ledger.preflight);
    const after = installer(fresh);
    // 同一候选提交的新失败也要落进回执，不能只记一个失去上下文的失败阶段。
    if (fresh.source.commit === commit && fresh.source.version === version)
      ledger.preflight = fresh;
    assertPreflight(fresh);
    if (
      fresh.source.commit !== commit ||
      fresh.source.version !== version ||
      before?.run?.id !== after?.run?.id ||
      before?.run?.attempt !== after?.run?.attempt ||
      before?.artifactId !== after?.artifactId
    ) {
      throw new Error("RELEASE_EVIDENCE_CHANGED");
    }
    ledger.preflight = fresh;
  };
  try {
    assertSourceUnchanged(checkout, ledger.preflight, run);
    console.log(`构建 Mac 应用 ${version}，连 ${PRODUCTION_ORIGIN}`);
    failureCode = "MAC_BUILD_FAILED";
    operations.build();
    const bundle = join(targetDirectory(), "release/bundle/macos/Assemble.app");
    operations.assertSigned(bundle);
    assertSourceUnchanged(checkout, ledger.preflight, run);
    ledger.phase = "mac_built";
    ledger.macBuild = { commit, version, serverOrigin: PRODUCTION_ORIGIN };
    ledger.recordedAt = new Date().toISOString();
    save(ledger);

    const out = join(checkout, "data/local/release", version);
    failureCode = "PREFLIGHT_CHANGED";
    recheck();
    rmSync(out, { recursive: true, force: true });
    failureCode = "STAGING_FAILED";
    const staged = operations.stage({ bundle, windows, out });
    if (staged.version !== version)
      throw new Error(`应用包的版本是 ${staged.version}，该是 ${version}。`);
    failureCode = "PREFLIGHT_CHANGED";
    recheck();
    assertSourceUnchanged(checkout, ledger.preflight, run);
    failureCode = "SERVER_ACTION_FAILED";
    // SSH 失败无法证明服务端没执行；先落盘未知，再发起服务器操作。
    ledger.serverAction = "outcome_unknown";
    ledger.serverIntent = apply ? "publish" : "validate";
    ledger.recordedAt = new Date().toISOString();
    save(ledger);
    operations.push(staged.directory, apply);
    ledger.serverAction = apply
      ? "publication_succeeded"
      : "validation_succeeded";
    ledger.phase = apply ? "published" : "server_validated";
    ledger.recordedAt = new Date().toISOString();
    failureCode = "LEDGER_WRITE_FAILED";
    console.log(`版本回执：${save(ledger)}`);
    failureCode = "LOCAL_CLEANUP_FAILED";
    rmSync(out, { recursive: true, force: true });
  } catch (error) {
    if (
      ledger.serverAction !== "publication_succeeded" &&
      ledger.serverAction !== "validation_succeeded"
    )
      ledger.phase = "failed";
    ledger.failureCode = failureCode;
    ledger.recordedAt = new Date().toISOString();
    save(ledger);
    throw error;
  } finally {
    prepared.close();
  }
}

if (import.meta.main) {
  if (process.platform !== "darwin") {
    console.error("发布只在 macOS 上做：更新私钥和本地证书都在发布用 Mac 上。");
    process.exit(2);
  }
  try {
    if (process.argv.slice(2).some((arg) => arg !== "--apply")) {
      throw new Error(
        "用法：bun run release:publish [--apply]；独立预检用 release:check。",
      );
    }
    await publishRelease(process.argv.includes("--apply"));
  } catch (error) {
    console.error(
      error instanceof Error ? error.message : "RELEASE_PUBLISH_FAILED",
    );
    process.exitCode = 1;
  }
}
