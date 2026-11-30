// 账本只记这次实际取得的证据；CI、包校验、服务器发布与设备安装分别表达。
// 每次追加独立回执，避免下一次检查覆盖之前的失败或发布结果。

import { randomUUID } from "node:crypto";
import {
  closeSync,
  fsyncSync,
  linkSync,
  lstatSync,
  mkdirSync,
  openSync,
  readdirSync,
  readFileSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import type { BuildReceipt } from "./build-receipt.ts";
import type { PreflightReport } from "./preflight.ts";

const root = fileURLToPath(new URL("../..", import.meta.url));

export const LEDGER_DIRECTORY = join(root, "data/local/release-ledger");

export type ReleasePhase =
  | "preflight"
  | "windows_verified"
  | "mac_built"
  | "server_validated"
  | "published"
  | "failed";

export interface ReleaseLedger {
  schemaVersion: 1;
  recordedAt: string;
  phase: ReleasePhase;
  preflight: PreflightReport;
  windowsArtifact: BuildReceipt | null;
  macBuild: {
    commit: string;
    version: string;
    serverOrigin: string;
  } | null;
  serverAction:
    | "not_attempted"
    | "validation_succeeded"
    | "publication_succeeded"
    | "outcome_unknown";
  serverIntent: "validate" | "publish" | null;
  // 当前还没有可证明这些版本的采集入口，不能从候选提交或健康检查猜出来。
  actualVersions: {
    serverDeployment: "unknown";
    databaseMigrations: "unknown";
    desktopMacos: "unknown";
    desktopWindows: "unknown";
    mcp: "unknown";
  };
  failureCode: string | null;
}

export function createLedger(preflight: PreflightReport): ReleaseLedger {
  return {
    schemaVersion: 1,
    recordedAt: new Date().toISOString(),
    phase: "preflight",
    preflight,
    windowsArtifact: null,
    macBuild: null,
    serverAction: "not_attempted",
    serverIntent: null,
    actualVersions: {
      serverDeployment: "unknown",
      databaseMigrations: "unknown",
      desktopMacos: "unknown",
      desktopWindows: "unknown",
      mcp: "unknown",
    },
    failureCode: null,
  };
}

/** 同目录先刷盘再公布，最终文件只追加；断电留下的临时文件不冒充完整回执。 */
export function appendLedger(
  ledger: ReleaseLedger,
  directory: string = LEDGER_DIRECTORY,
): string {
  mkdirSync(directory, { recursive: true, mode: 0o700 });
  const temporary = join(directory, `.${randomUUID()}.tmp`);
  const descriptor = openSync(temporary, "wx", 0o600);
  try {
    writeFileSync(descriptor, `${JSON.stringify(ledger, null, 2)}\n`);
    fsyncSync(descriptor);
  } finally {
    closeSync(descriptor);
  }
  try {
    // 序号单调递增；同毫秒、跨进程碰撞和时钟回拨都不能靠随机 UUID 决定阶段顺序。
    let stamp = BigInt(Date.now()) * 1_000_000n;
    for (const file of readdirSync(directory)) {
      const match = /^(\d+)(?:-[0-9a-f-]+)?\.json$/.exec(file);
      if (match?.[1] && BigInt(match[1]) >= stamp)
        stamp = BigInt(match[1]) + 1n;
    }
    while (true) {
      const destination = join(directory, `${stamp}.json`);
      try {
        linkSync(temporary, destination);
        return destination;
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code !== "EEXIST") throw error;
        stamp += 1n;
      }
    }
  } finally {
    unlinkSync(temporary);
  }
}

const PHASES: ReleasePhase[] = [
  "preflight",
  "windows_verified",
  "mac_built",
  "server_validated",
  "published",
  "failed",
];

/** 读取失败必须显式报出，不能把损坏或未来版本账本当成没有历史。 */
export function readLedger(
  directory: string = LEDGER_DIRECTORY,
): ReleaseLedger[] {
  let files: string[];
  try {
    files = readdirSync(directory);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return [];
    throw new Error("RELEASE_LEDGER_READ_FAILED");
  }
  return files
    .filter((name) => /^\d+(?:-[0-9a-f-]+)?\.json$/.test(name))
    .sort((left, right) => {
      const a = BigInt(left.split(/[.-]/)[0] ?? "0");
      const b = BigInt(right.split(/[.-]/)[0] ?? "0");
      return a < b ? -1 : a > b ? 1 : left.localeCompare(right);
    })
    .map((name) => {
      let record: ReleaseLedger;
      try {
        const info = lstatSync(join(directory, name));
        if (!info.isFile() || info.isSymbolicLink() || info.size > 1024 * 1024)
          throw new Error();
        const data = readFileSync(join(directory, name), "utf8");
        if (Buffer.byteLength(data) > 1024 * 1024) throw new Error();
        record = JSON.parse(data) as ReleaseLedger;
        if (
          record.schemaVersion !== 1 ||
          !PHASES.includes(record.phase) ||
          !Number.isFinite(Date.parse(record.recordedAt)) ||
          !/^(?:[0-9a-f]{40})?$/.test(record.preflight.source.commit) ||
          !/^(?:0\.1\.[1-9]\d*)?$/.test(record.preflight.source.version) ||
          ((!record.preflight.source.commit ||
            !record.preflight.source.version) &&
            (record.preflight.ready || !record.preflight.source.reasonCode)) ||
          !Array.isArray(record.preflight.checks) ||
          typeof record.preflight.ready !== "boolean" ||
          !record.actualVersions
        ) {
          throw new Error();
        }
      } catch {
        throw new Error(`RELEASE_LEDGER_INVALID: ${name}`);
      }
      return record;
    });
}

export function ledgerSummary(record: ReleaseLedger): string {
  const { source } = record.preflight;
  const phase = {
    preflight: "CI 预检已记录，安装包尚未校验",
    windows_verified: "发布预检通过，可开始本机打包",
    mac_built: "Mac 已构建，服务器尚未校验",
    server_validated: "服务器校验成功，未执行发布",
    published: "服务器发布命令成功，设备升级尚未核实",
    failed: "本次检查或发布未完成",
  }[record.phase];
  const lines = [
    `${source.version || "候选版本未知"} · ${source.commit || "提交未知"}`,
    `记录时间：${record.recordedAt}`,
    `本次阶段：${phase}`,
    source.reasonCode === "SOURCE_UNAVAILABLE"
      ? "工作树与 Git 历史：未知"
      : `工作树：${source.clean ? "干净" : "有未提交修改"}；Git 历史：${source.fullHistory ? "完整" : "浅克隆"}`,
  ];
  if (source.reasonCode) lines.push(`源码检查：${source.reasonCode}`);
  for (const check of record.preflight.checks) {
    lines.push(
      `${check.workflow}：${check.state}${check.reason ? `（${check.reason}）` : ""}`,
    );
    if (check.run) lines.push(`  ${check.run.url}`);
  }
  lines.push(
    `Windows 包：${record.windowsArtifact ? "来源、版本与字节摘要已校验" : "未校验"}`,
    "服务端实际部署／迁移、Mac／Windows 实装、MCP 版本：未核实",
  );
  if (record.serverAction === "outcome_unknown") {
    lines.push(
      record.serverIntent === "publish"
        ? "服务器发布结果未知；需要先核查，不能推断没有发布。"
        : "服务器校验结果未知；需要先核查，本次未请求发布。",
    );
  }
  if (record.failureCode) lines.push(`失败阶段：${record.failureCode}`);
  return lines.join("\n");
}

if (import.meta.main) {
  try {
    const records = readLedger();
    if (records.length === 0) {
      console.log(
        "尚无版本回执。运行 bun run release:check 生成一次检查记录。",
      );
    } else {
      // 每个提交只展示最近一次回执，旧阶段与失败仍完整保留在目录里。
      const latest = new Map<string, ReleaseLedger>();
      for (const record of records) {
        latest.set(record.preflight.source.commit, record);
      }
      console.log(
        [...latest.values()].reverse().map(ledgerSummary).join("\n\n"),
      );
    }
  } catch (error) {
    console.error(
      error instanceof Error ? error.message : "RELEASE_LEDGER_FAILED",
    );
    process.exitCode = 1;
  }
}
