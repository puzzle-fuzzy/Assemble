// 回执只证明这一批安装包的构建身份与字节，不代替更新签名或平台签名。
import { createHash, randomUUID } from "node:crypto";
import { lstat, open, rename, unlink } from "node:fs/promises";
import { join } from "node:path";
import { PRODUCTION_ORIGIN, resolveBuildInfo } from "./build-info.mts";

export type BuildReceiptPlatform = "windows-x86_64" | "darwin-aarch64";

export interface BuildReceipt {
  schemaVersion: 1;
  commit: string;
  version: string;
  serverOrigin: string;
  platform: BuildReceiptPlatform;
  runId: number | null;
  runAttempt: number | null;
  artifacts: { fileName: string; size: number; sha256: string }[];
}

export type BuildReceiptIdentity = Omit<
  BuildReceipt,
  "schemaVersion" | "artifacts"
>;
export interface WriteBuildReceiptOptions extends BuildReceiptIdentity {
  directory: string;
}
export interface ExpectedWindowsReceipt {
  commit: string;
  version: string;
  serverOrigin: string;
  runId: number;
  runAttempt: number;
}

export const BUILD_RECEIPT_FILE = "build-receipt.json";
const MAX_RECEIPT_BYTES = 16 * 1024;

function positive(value: unknown): value is number {
  return Number.isSafeInteger(value) && (value as number) > 0;
}

function checkedIdentity(identity: BuildReceiptIdentity): BuildReceiptIdentity {
  if (
    typeof identity.commit !== "string" ||
    !/^[0-9a-f]{40}$/.test(identity.commit) ||
    typeof identity.version !== "string" ||
    !/^\d+\.\d+\.\d+$/.test(identity.version) ||
    !["windows-x86_64", "darwin-aarch64"].includes(identity.platform) ||
    !(
      (identity.runId === null && identity.runAttempt === null) ||
      (positive(identity.runId) && positive(identity.runAttempt))
    )
  )
    throw new Error("INVALID_BUILD_RECEIPT_IDENTITY");
  if (
    typeof identity.serverOrigin !== "string" ||
    !identity.serverOrigin.trim()
  )
    throw new Error(
      "ASSEMBLE_SERVER_ORIGIN must be explicit for a release build",
    );
  const serverOrigin = resolveBuildInfo(identity.version, identity.commit, {
    ASSEMBLE_SERVER_ORIGIN: identity.serverOrigin,
  }).website;
  return {
    commit: identity.commit,
    version: identity.version,
    serverOrigin,
    platform: identity.platform,
    runId: identity.runId,
    runAttempt: identity.runAttempt,
  };
}

function runNumber(value: string | undefined): number | null {
  if (value === undefined) return null;
  if (!/^[1-9]\d*$/.test(value) || !positive(Number(value)))
    throw new Error("INVALID_BUILD_RECEIPT_RUN");
  return Number(value);
}

/** 定制构建没有标准回执；正常构建先核对公开身份，失败时尚未启动打包。 */
export function buildReceiptIdentity(options: {
  commit: string;
  version: string;
  environment: Record<string, string | undefined>;
  forwarded: readonly string[];
  platform: string;
  arch: string;
}): BuildReceiptIdentity | null {
  if (
    options.forwarded.length > 0 ||
    options.environment.ASSEMBLE_BUILD_VERSION?.trim()
  )
    return null;
  const platform =
    options.platform === "win32" && options.arch === "x64"
      ? "windows-x86_64"
      : options.platform === "darwin" && options.arch === "arm64"
        ? "darwin-aarch64"
        : null;
  if (platform === null) return null;
  const runId = runNumber(options.environment.GITHUB_RUN_ID);
  const runAttempt = runNumber(options.environment.GITHUB_RUN_ATTEMPT);
  if (
    options.environment.GITHUB_ACTIONS === "true" &&
    (runId === null || runAttempt === null)
  )
    throw new Error("INVALID_BUILD_RECEIPT_RUN");
  return checkedIdentity({
    commit: options.commit,
    version: options.version,
    serverOrigin: options.environment.ASSEMBLE_SERVER_ORIGIN ?? "",
    platform,
    runId,
    runAttempt,
  });
}

function artifactName(identity: BuildReceiptIdentity): string {
  return identity.platform === "windows-x86_64"
    ? `Assemble_${identity.version}_x64-setup.exe`
    : `Assemble_${identity.version}_aarch64.dmg`;
}

/** 分块读安装包，显式关句柄，避免大包常驻内存或阻塞 Windows 清理。 */
async function artifact(directory: string, fileName: string) {
  const path = join(directory, fileName);
  const before = await lstat(path);
  if (!before.isFile() || before.isSymbolicLink() || !positive(before.size))
    throw new Error("BUILD_RECEIPT_ARTIFACT_REQUIRED");
  const file = await open(path, "r");
  try {
    const info = await file.stat();
    if (!info.isFile() || info.size !== before.size)
      throw new Error("BUILD_RECEIPT_ARTIFACT_CHANGED");
    const hash = createHash("sha256");
    const buffer = Buffer.alloc(64 * 1024);
    let size = 0;
    while (true) {
      const { bytesRead } = await file.read(buffer);
      if (bytesRead === 0) break;
      size += bytesRead;
      hash.update(buffer.subarray(0, bytesRead));
    }
    const after = await file.stat();
    if (
      size !== info.size ||
      after.size !== info.size ||
      after.mtimeMs !== info.mtimeMs
    )
      throw new Error("BUILD_RECEIPT_ARTIFACT_CHANGED");
    return { fileName, size, sha256: hash.digest("hex") };
  } finally {
    await file.close();
  }
}

export async function writeBuildReceipt(
  options: WriteBuildReceiptOptions,
): Promise<BuildReceipt> {
  const { directory, ...given } = options;
  const identity = checkedIdentity(given);
  const receipt: BuildReceipt = {
    schemaVersion: 1,
    ...identity,
    artifacts: [await artifact(directory, artifactName(identity))],
  };
  const temporary = join(directory, `.build-receipt-${randomUUID()}.tmp`);
  const file = await open(temporary, "wx", 0o644);
  try {
    try {
      await file.writeFile(`${JSON.stringify(receipt, null, 2)}\n`);
    } finally {
      await file.close();
    }
    await rename(temporary, join(directory, BUILD_RECEIPT_FILE));
  } finally {
    await unlink(temporary).catch((error: NodeJS.ErrnoException) => {
      if (error.code !== "ENOENT") throw error;
    });
  }
  return receipt;
}

function hasKeys(
  value: unknown,
  keys: string[],
): value is Record<string, unknown> {
  return (
    typeof value === "object" &&
    value !== null &&
    !Array.isArray(value) &&
    Object.keys(value).length === keys.length &&
    keys.every((key) => Object.hasOwn(value, key))
  );
}

async function readReceipt(directory: string): Promise<unknown> {
  const path = join(directory, BUILD_RECEIPT_FILE);
  const info = await lstat(path);
  if (!info.isFile() || info.isSymbolicLink() || info.size > MAX_RECEIPT_BYTES)
    throw new Error("INVALID_BUILD_RECEIPT");
  const file = await open(path, "r");
  try {
    const buffer = Buffer.alloc(MAX_RECEIPT_BYTES + 1);
    let length = 0;
    while (length < buffer.length) {
      const { bytesRead } = await file.read(
        buffer,
        length,
        buffer.length - length,
      );
      if (bytesRead === 0) break;
      length += bytesRead;
    }
    if (length > MAX_RECEIPT_BYTES) throw new Error("INVALID_BUILD_RECEIPT");
    return JSON.parse(
      new TextDecoder("utf-8", { fatal: true }).decode(
        buffer.subarray(0, length),
      ),
    );
  } finally {
    await file.close();
  }
}

/** 正式发布只接收指定运行的 Windows 包；回执字段与实际下载字节缺一不可。 */
export async function validateWindowsReceipt(
  directory: string,
  expected: ExpectedWindowsReceipt,
): Promise<BuildReceipt> {
  if (!positive(expected.runId) || !positive(expected.runAttempt))
    throw new Error("INVALID_BUILD_RECEIPT_RUN");
  const identity = checkedIdentity({ ...expected, platform: "windows-x86_64" });
  if (identity.serverOrigin !== PRODUCTION_ORIGIN)
    throw new Error("BUILD_RECEIPT_PRODUCTION_ORIGIN_REQUIRED");
  let value: unknown;
  try {
    value = await readReceipt(directory);
  } catch {
    throw new Error("INVALID_BUILD_RECEIPT");
  }
  if (
    !hasKeys(value, [
      "schemaVersion",
      "commit",
      "version",
      "serverOrigin",
      "platform",
      "runId",
      "runAttempt",
      "artifacts",
    ]) ||
    value.schemaVersion !== 1 ||
    value.commit !== identity.commit ||
    value.version !== identity.version ||
    value.serverOrigin !== identity.serverOrigin ||
    value.platform !== identity.platform ||
    value.runId !== identity.runId ||
    value.runAttempt !== identity.runAttempt ||
    !Array.isArray(value.artifacts) ||
    value.artifacts.length !== 1
  )
    throw new Error("BUILD_RECEIPT_IDENTITY_MISMATCH");
  const recorded: unknown = value.artifacts[0];
  if (
    !hasKeys(recorded, ["fileName", "size", "sha256"]) ||
    recorded.fileName !== artifactName(identity) ||
    !positive(recorded.size) ||
    typeof recorded.sha256 !== "string" ||
    !/^[0-9a-f]{64}$/.test(recorded.sha256)
  )
    throw new Error("INVALID_BUILD_RECEIPT_ARTIFACT");
  const actual = await artifact(directory, artifactName(identity));
  if (actual.size !== recorded.size || actual.sha256 !== recorded.sha256)
    throw new Error("BUILD_RECEIPT_ARTIFACT_MISMATCH");
  return { schemaVersion: 1, ...identity, artifacts: [actual] };
}
