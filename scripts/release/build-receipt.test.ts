import { afterEach, describe, expect, test } from "bun:test";
import { createHash } from "node:crypto";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { PRODUCTION_ORIGIN } from "./build-info.mts";
import {
  BUILD_RECEIPT_FILE,
  type BuildReceiptIdentity,
  buildReceiptIdentity,
  type ExpectedWindowsReceipt,
  validateWindowsReceipt,
  writeBuildReceipt,
} from "./build-receipt.ts";

const owned: string[] = [];
afterEach(async () => {
  for (const directory of owned.splice(0))
    await rm(directory, { recursive: true, force: true });
});
const expected: ExpectedWindowsReceipt = {
  commit: "a".repeat(40),
  version: "0.1.431",
  serverOrigin: PRODUCTION_ORIGIN,
  runId: 12345,
  runAttempt: 2,
};
const identity: BuildReceiptIdentity = {
  ...expected,
  platform: "windows-x86_64",
};
const fileName = `Assemble_${expected.version}_x64-setup.exe`;

async function setup() {
  const directory = await mkdtemp(join(tmpdir(), "assemble-build-receipt-"));
  owned.push(directory);
  // 跨过多个读取块，避免只对碰巧一次就读完的小包验证摘要。
  const bytes = Buffer.alloc(160 * 1024, 0x41);
  bytes.write("MZ");
  const installer = join(directory, fileName);
  await writeFile(installer, bytes);
  return { directory, installer, bytes };
}

async function replace(directory: string, receipt: unknown) {
  await writeFile(join(directory, BUILD_RECEIPT_FILE), JSON.stringify(receipt));
}

describe("构建回执与安装包字节", () => {
  test("只记录当前版本的确定安装包，正式校验匹配身份并重新读取字节", async () => {
    const { directory, bytes } = await setup();
    await writeFile(
      join(directory, "Assemble_0.1.430_x64-setup.exe"),
      "MZ old",
    );
    const receipt = await writeBuildReceipt({ directory, ...identity });
    expect(receipt).toEqual({
      schemaVersion: 1,
      ...identity,
      artifacts: [
        {
          fileName,
          size: bytes.length,
          sha256: createHash("sha256").update(bytes).digest("hex"),
        },
      ],
    });
    expect(await validateWindowsReceipt(directory, expected)).toEqual(receipt);
    const stored = await readFile(join(directory, BUILD_RECEIPT_FILE), "utf8");
    expect(stored).not.toContain(directory);
    expect(JSON.parse(stored)).toEqual(receipt);
  });

  test("同一提交的预览包不能发布到正式来源，声明预览expected也不能绕过", async () => {
    const { directory } = await setup();
    const preview = { ...identity, serverOrigin: "https://preview.example" };
    await writeBuildReceipt({ directory, ...preview });
    await expect(validateWindowsReceipt(directory, expected)).rejects.toThrow(
      "IDENTITY_MISMATCH",
    );
    await expect(
      validateWindowsReceipt(directory, {
        ...expected,
        serverOrigin: preview.serverOrigin,
      }),
    ).rejects.toThrow("PRODUCTION_ORIGIN_REQUIRED");
  });

  test("提交、版本、平台、运行与重跑次数必须逐项一致", async () => {
    const { directory } = await setup();
    const receipt = await writeBuildReceipt({ directory, ...identity });
    for (const changes of [
      { commit: "b".repeat(40) },
      { commit: identity.commit.slice(0, 7) },
      { version: "0.1.430" },
      { platform: "darwin-aarch64" },
      { runId: expected.runId + 1 },
      { runAttempt: expected.runAttempt + 1 },
      { runId: null, runAttempt: null },
    ]) {
      await replace(directory, { ...receipt, ...changes });
      await expect(validateWindowsReceipt(directory, expected)).rejects.toThrow(
        "IDENTITY_MISMATCH",
      );
    }
  });

  test("内容改坏即使长度相同也拒绝，增减字节和丢包同样失败", async () => {
    const { directory, installer, bytes } = await setup();
    await writeBuildReceipt({ directory, ...identity });
    bytes[100] = 0x42;
    await writeFile(installer, bytes);
    await expect(validateWindowsReceipt(directory, expected)).rejects.toThrow(
      "ARTIFACT_MISMATCH",
    );
    await writeFile(installer, "MZ truncated");
    await expect(validateWindowsReceipt(directory, expected)).rejects.toThrow(
      "ARTIFACT_MISMATCH",
    );
    await rm(installer);
    await expect(validateWindowsReceipt(directory, expected)).rejects.toThrow();
  });

  test("无回执、损坏或超大JSON、未知字段及协议版本失败关闭", async () => {
    const { directory } = await setup();
    await expect(validateWindowsReceipt(directory, expected)).rejects.toThrow(
      "INVALID_BUILD_RECEIPT",
    );
    const receipt = await writeBuildReceipt({ directory, ...identity });
    for (const text of ["{", " ".repeat(16 * 1024 + 1)]) {
      await writeFile(join(directory, BUILD_RECEIPT_FILE), text);
      await expect(validateWindowsReceipt(directory, expected)).rejects.toThrow(
        "INVALID_BUILD_RECEIPT",
      );
    }
    for (const value of [
      { ...receipt, schemaVersion: 2 },
      { ...receipt, environment: { unexpected: "value" } },
      { ...receipt, artifacts: [] },
      { ...receipt, artifacts: [...receipt.artifacts, ...receipt.artifacts] },
    ]) {
      await replace(directory, value);
      await expect(validateWindowsReceipt(directory, expected)).rejects.toThrow(
        "IDENTITY_MISMATCH",
      );
    }
  });

  test("不接受路径式文件名、伪摘要和非普通安装包", async () => {
    const { directory, installer } = await setup();
    const receipt = await writeBuildReceipt({ directory, ...identity });
    const recorded = receipt.artifacts[0];
    if (!recorded) throw new Error("The fixture must have an artifact");
    for (const changes of [
      { fileName: `../${fileName}` },
      { fileName: "Assemble_0.1.430_x64-setup.exe" },
      { sha256: "not-a-hash" },
      { size: 0 },
      { size: "163840" },
      { path: "/unexpected" },
    ]) {
      await replace(directory, {
        ...receipt,
        artifacts: [{ ...recorded, ...changes }],
      });
      await expect(validateWindowsReceipt(directory, expected)).rejects.toThrow(
        "INVALID_BUILD_RECEIPT_ARTIFACT",
      );
    }
    await rm(installer);
    await mkdir(installer);
    await expect(writeBuildReceipt({ directory, ...identity })).rejects.toThrow(
      "ARTIFACT_REQUIRED",
    );
  });

  test("本地回执的空运行身份不能冒充CI，错误expected也不能放行", async () => {
    const { directory } = await setup();
    await writeBuildReceipt({
      directory,
      ...identity,
      runId: null,
      runAttempt: null,
    });
    await expect(validateWindowsReceipt(directory, expected)).rejects.toThrow(
      "IDENTITY_MISMATCH",
    );
    for (const runId of [0, -1, 1.5, Number.NaN]) {
      await expect(
        validateWindowsReceipt(directory, { ...expected, runId }),
      ).rejects.toThrow("INVALID_BUILD_RECEIPT_RUN");
    }
  });

  test("Mac回执只指向当前DMG；再次写入后句柄已释放且不混进额外属性", async () => {
    const { directory } = await setup();
    const dmg = `Assemble_${expected.version}_aarch64.dmg`;
    await writeFile(join(directory, dmg), "dmg bytes");
    const options = {
      directory,
      ...identity,
      platform: "darwin-aarch64" as const,
      runId: null,
      runAttempt: null,
      unexpected: "must not be serialized",
    };
    const first = await writeBuildReceipt(options);
    expect(first.artifacts.map((item) => item.fileName)).toEqual([dmg]);
    expect(JSON.stringify(first)).not.toContain("unexpected");
    expect(await writeBuildReceipt(options)).toEqual(first);
    await rm(join(directory, BUILD_RECEIPT_FILE));
  });
});

describe("标准构建的回执身份", () => {
  function options(environment: Record<string, string | undefined> = {}) {
    return {
      commit: identity.commit,
      version: identity.version,
      environment: {
        ASSEMBLE_SERVER_ORIGIN: PRODUCTION_ORIGIN,
        ...environment,
      },
      forwarded: [] as string[],
      platform: "win32",
      arch: "x64",
    };
  }

  test("只有显式有效来源和完整提交可用，环境全集不进入身份", () => {
    expect(
      buildReceiptIdentity(
        options({
          GITHUB_RUN_ID: "12345",
          GITHUB_RUN_ATTEMPT: "2",
          UNRELATED: "not copied",
        }),
      ),
    ).toEqual(identity);
    expect(
      buildReceiptIdentity(
        options({ ASSEMBLE_SERVER_ORIGIN: `${PRODUCTION_ORIGIN}/` }),
      )?.serverOrigin,
    ).toBe(PRODUCTION_ORIGIN);
    for (const origin of [
      undefined,
      "",
      " ",
      "https://example.test/path",
      "https://name:password@example.test",
    ]) {
      expect(() =>
        buildReceiptIdentity(options({ ASSEMBLE_SERVER_ORIGIN: origin })),
      ).toThrow();
    }
    expect(() =>
      buildReceiptIdentity({
        ...options(),
        commit: identity.commit.slice(0, 7),
      }),
    ).toThrow("INVALID_BUILD_RECEIPT_IDENTITY");
  });

  test("本机允许成对空运行身份，CI缺失或无效字段不猜测", () => {
    expect(buildReceiptIdentity(options())).toEqual({
      ...identity,
      runId: null,
      runAttempt: null,
    });
    for (const environment of [
      { GITHUB_ACTIONS: "true" },
      { GITHUB_RUN_ID: "12345" },
      { GITHUB_RUN_ID: "0", GITHUB_RUN_ATTEMPT: "2" },
      { GITHUB_RUN_ID: "12345", GITHUB_RUN_ATTEMPT: "not-an-attempt" },
    ]) {
      expect(() => buildReceiptIdentity(options(environment))).toThrow();
    }
  });

  test("版本覆盖、debug和任意定制参数不冒充标准发布构建", () => {
    for (const forwarded of [
      ["--debug"],
      ["--config", "{}"],
      ["--bundles", "app"],
      ["--target", "x86_64-pc-windows-msvc"],
    ]) {
      expect(
        buildReceiptIdentity({
          ...options({ ASSEMBLE_SERVER_ORIGIN: undefined }),
          forwarded,
        }),
      ).toBeNull();
    }
    expect(
      buildReceiptIdentity(options({ ASSEMBLE_BUILD_VERSION: "0.1.999" })),
    ).toBeNull();
    expect(
      buildReceiptIdentity({ ...options(), platform: "linux" }),
    ).toBeNull();
    expect(
      buildReceiptIdentity({ ...options(), platform: "darwin", arch: "arm64" })
        ?.platform,
    ).toBe("darwin-aarch64");
  });
});
