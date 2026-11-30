import { describe, expect, spyOn, test } from "bun:test";
import {
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { PRODUCTION_ORIGIN } from "./build-info.mts";
import { writeBuildReceipt } from "./build-receipt.ts";
import {
  appendLedger,
  createLedger,
  ledgerSummary,
  type ReleaseLedger,
  readLedger,
} from "./ledger.ts";
import type { PreflightReport, Workflow } from "./preflight.ts";
import { checkRelease, publishRelease } from "./publish.ts";

const COMMIT = "a".repeat(40);
const VERSION = "0.1.159";
const JOBS: Record<Workflow, string[]> = {
  "verify.yml": ["macOS（arm64）", "Windows（x64）"],
  "server.yml": ["服务端镜像（linux/amd64）"],
  "release.yml": ["桌面端 macOS（arm64）", "桌面端 Windows（x64）"],
};

function report(): PreflightReport {
  return {
    schemaVersion: 1,
    checkedAt: "2026-11-30T02:00:00.000Z",
    source: {
      repository: "puzzle-fuzzy/Assemble",
      commit: COMMIT,
      version: VERSION,
      serverOrigin: PRODUCTION_ORIGIN,
      clean: true,
      fullHistory: true,
      remoteMatches: true,
      sourceConsistent: true,
      reasonCode: null,
    },
    checks: (Object.keys(JOBS) as Workflow[]).map((workflow, index) => ({
      workflow,
      state: "passed",
      reason: null,
      reasonCode: null,
      run: {
        id: index + 1,
        attempt: 2,
        commit: COMMIT,
        url: `https://github.com/puzzle-fuzzy/Assemble/actions/runs/${index + 1}`,
        createdAt: "2026-11-30T01:00:00.000Z",
        status: "completed",
        conclusion: "success",
      },
      jobs: JOBS[workflow].map((name) => ({
        name,
        status: "completed",
        conclusion: "success",
      })),
      ...(workflow === "release.yml" ? { artifactId: 42 } : {}),
    })),
    ready: true,
  };
}

async function fixture() {
  const directory = mkdtempSync(join(tmpdir(), "assemble-release-flow-"));
  const artifacts = join(directory, "artifact");
  mkdirSync(join(artifacts, "nsis"), { recursive: true });
  const exe = join(artifacts, "nsis", `Assemble_${VERSION}_x64-setup.exe`);
  writeFileSync(exe, "MZ synthetic installer for byte verification");
  await writeBuildReceipt({
    directory: join(artifacts, "nsis"),
    commit: COMMIT,
    version: VERSION,
    serverOrigin: PRODUCTION_ORIGIN,
    platform: "windows-x86_64",
    runId: 3,
    runAttempt: 2,
  });
  const records: ReleaseLedger[] = [];
  const calls: string[] = [];
  let currentCommit = COMMIT;
  let temporary = "";
  const options = {
    root: directory,
    inspect: () => report(),
    save: (record: ReleaseLedger) => {
      records.push(structuredClone(record));
      return "synthetic-receipt.json";
    },
    run: (program: string, args: string[]) => {
      calls.push(`${program} ${args.join(" ")}`);
      if (program === "gh" && args[0] === "run" && args[1] === "download") {
        expect(args[args.indexOf("--repo") + 1]).toBe(
          "github.com/puzzle-fuzzy/Assemble",
        );
        temporary = args[args.indexOf("--dir") + 1] ?? "";
        cpSync(artifacts, temporary, { recursive: true });
        return "";
      }
      if (program !== "git") throw new Error("unexpected command");
      if (args[0] === "status") return "";
      if (args[0] === "remote")
        return "https://github.com/puzzle-fuzzy/Assemble.git";
      if (args[0] === "rev-list") return "159";
      return args.includes("--is-shallow-repository") ? "false" : currentCommit;
    },
    operations: {
      build: () => {
        calls.push("build");
      },
      assertSigned: () => {
        calls.push("codesign");
      },
      stage: ({ out }: { out: string }) => {
        calls.push("stage");
        return { version: VERSION, directory: out };
      },
      push: (_directory: string, apply: boolean) => {
        calls.push(apply ? "publish" : "server-validate");
      },
    },
  };
  return {
    directory,
    exe,
    records,
    calls,
    options,
    artifacts,
    temporary: () => temporary,
    changeCommit: () => {
      currentCommit = "b".repeat(40);
    },
    close: () => rmSync(directory, { recursive: true, force: true }),
  };
}

describe("发布流程的证据与副作用边界", () => {
  test("任一基础预检失败，下载、构建、签名与服务器都不会执行", async () => {
    const f = await fixture();
    try {
      const blocked = report();
      blocked.source.clean = false;
      blocked.source.reasonCode = "DIRTY_WORKTREE";
      blocked.ready = false;
      f.options.inspect = () => blocked;
      await expect(publishRelease(true, f.options)).rejects.toThrow(
        "RELEASE_CHECK_BLOCKED",
      );
      expect(f.calls).toEqual([]);
      expect(f.records.at(-1)?.failureCode).toBe("PREFLIGHT_BLOCKED");
      expect(f.records.at(-1)?.serverAction).toBe("not_attempted");
    } finally {
      f.close();
    }
  });

  test.each(["origin", "digest", "attempt", "missing"])(
    "安装包%s不符时不能进入签名或服务器",
    async (problem) => {
      const f = await fixture();
      try {
        const file = join(f.artifacts, "nsis/build-receipt.json");
        const receipt = JSON.parse(readFileSync(file, "utf8"));
        if (problem === "origin")
          receipt.serverOrigin = "https://preview.example.test";
        if (problem === "attempt") receipt.runAttempt = 1;
        if (problem === "digest")
          writeFileSync(f.exe, "MZ changed after the build receipt");
        if (problem === "missing") rmSync(file);
        else writeFileSync(file, JSON.stringify(receipt));
        await expect(publishRelease(true, f.options)).rejects.toThrow();
        expect(
          f.calls.some((call) =>
            ["build", "codesign", "stage", "publish"].includes(call),
          ),
        ).toBe(false);
        expect(f.records.at(-1)?.phase).toBe("failed");
        expect(existsSync(f.temporary())).toBe(false);
      } finally {
        f.close();
      }
    },
  );

  test("独立预检校验真实文件后只记候选，不会报告已发布或已安装", async () => {
    const f = await fixture();
    try {
      const checked = await checkRelease(f.options);
      try {
        expect(existsSync(checked.windows)).toBe(true);
        expect(checked.ledger.phase).toBe("windows_verified");
        expect(checked.ledger.serverAction).toBe("not_attempted");
        expect(Object.values(checked.ledger.actualVersions)).toEqual(
          Array(5).fill("unknown"),
        );
        expect(checked.ledger.windowsArtifact?.artifacts[0]?.sha256).toMatch(
          /^[a-f0-9]{64}$/,
        );
        expect(
          f.calls.some((call) => ["build", "stage", "publish"].includes(call)),
        ).toBe(false);
      } finally {
        checked.close();
      }
      expect(existsSync(f.temporary())).toBe(false);
    } finally {
      f.close();
    }
  });

  test("下载校验期间源码变更会在构建和签名前阻止", async () => {
    const f = await fixture();
    try {
      const run = f.options.run;
      f.options.run = (program, args) => {
        const output = run(program, args);
        if (program === "gh") f.changeCommit();
        return output;
      };
      await expect(publishRelease(true, f.options)).rejects.toThrow();
      expect(f.calls).not.toContain("build");
      expect(f.calls).not.toContain("stage");
    } finally {
      f.close();
    }
  });

  test("安装包下载后记账失败仍清理临时文件", async () => {
    const f = await fixture();
    try {
      let writes = 0;
      f.options.save = () => {
        writes += 1;
        if (writes > 1) throw new Error("disk full");
        return "synthetic-receipt.json";
      };
      await expect(checkRelease(f.options)).rejects.toThrow("disk full");
      expect(existsSync(f.temporary())).toBe(false);
    } finally {
      f.close();
    }
  });

  test.each(["ci-failed", "installer-changed"])(
    "打包期间%s必须重新预检，不能签名或发送",
    async (problem) => {
      const f = await fixture();
      try {
        let checks = 0;
        f.options.inspect = () => {
          checks += 1;
          const latest = report();
          if (checks > 1) {
            if (problem === "ci-failed") {
              latest.ready = false;
              const verify = latest.checks.find(
                (check) => check.workflow === "verify.yml",
              );
              if (!verify) throw new Error("missing fixture verify job");
              verify.state = "failed";
            } else {
              const installer = latest.checks.find(
                (check) => check.workflow === "release.yml",
              )?.run;
              if (!installer) throw new Error("missing fixture installer run");
              installer.attempt = 3;
            }
          }
          return latest;
        };
        await expect(publishRelease(true, f.options)).rejects.toThrow();
        expect(f.calls).not.toContain("stage");
        expect(f.calls).not.toContain("publish");
        expect(f.records.at(-1)?.failureCode).toBe("PREFLIGHT_CHANGED");
      } finally {
        f.close();
      }
    },
  );

  test("服务器成功后本机记账失败保留成功事实", async () => {
    const f = await fixture();
    try {
      f.options.save = (record) => {
        f.records.push(structuredClone(record));
        if (record.serverAction === "publication_succeeded")
          throw new Error("ledger unavailable");
        return "synthetic-receipt.json";
      };
      await expect(publishRelease(true, f.options)).rejects.toThrow(
        "ledger unavailable",
      );
      expect(f.records.at(-1)?.phase).toBe("published");
      expect(f.records.at(-1)?.serverAction).toBe("publication_succeeded");
      expect(f.records.at(-1)?.failureCode).toBe("LEDGER_WRITE_FAILED");
      expect(existsSync(f.temporary())).toBe(false);
    } finally {
      f.close();
    }
  });

  test.each([false, true])(
    "服务器成功结果和设备实际版本分别记录，apply=%s",
    async (apply) => {
      const f = await fixture();
      try {
        await publishRelease(apply, f.options);
        expect(
          f.calls.filter((call) =>
            [
              "build",
              "codesign",
              "stage",
              "publish",
              "server-validate",
            ].includes(call),
          ),
        ).toEqual([
          "build",
          "codesign",
          "stage",
          apply ? "publish" : "server-validate",
        ]);
        expect(f.records.at(-1)?.phase).toBe(
          apply ? "published" : "server_validated",
        );
        expect(f.records.at(-1)?.actualVersions.desktopWindows).toBe("unknown");
        expect(f.records.at(-2)?.serverAction).toBe("outcome_unknown");
      } finally {
        f.close();
      }
    },
  );

  test("SSH失败保留服务器结果未知，不宣称未发布，不自动重试", async () => {
    const f = await fixture();
    try {
      f.options.operations.push = () => {
        f.calls.push("publish");
        throw new Error("connection lost");
      };
      await expect(publishRelease(true, f.options)).rejects.toThrow(
        "connection lost",
      );
      expect(f.calls.filter((call) => call === "publish")).toHaveLength(1);
      expect(f.records.at(-1)?.serverAction).toBe("outcome_unknown");
      expect(f.records.at(-1)?.phase).toBe("failed");
      expect(ledgerSummary(f.records.at(-1) as ReleaseLedger)).toContain(
        "先核查",
      );
    } finally {
      f.close();
    }
  });

  test("打包后源码改变或产物版本错误都不能发送到服务器", async () => {
    for (const problem of ["source", "version"]) {
      const f = await fixture();
      try {
        f.options.operations.stage = ({ out }) => {
          if (problem === "source") f.changeCommit();
          return {
            version: problem === "version" ? "0.1.158" : VERSION,
            directory: out,
          };
        };
        await expect(publishRelease(true, f.options)).rejects.toThrow();
        expect(f.calls).not.toContain("publish");
        expect(f.records.at(-1)?.serverAction).toBe("not_attempted");
      } finally {
        f.close();
      }
    }
  });
});

describe("追加式版本账本", () => {
  test("每个阶段单独落盘，旧失败不被覆盖，未知版本不被推断", () => {
    const directory = mkdtempSync(join(tmpdir(), "assemble-ledger-"));
    try {
      const ledger = createLedger(report());
      const first = appendLedger(ledger, directory);
      ledger.phase = "failed";
      ledger.failureCode = "PREFLIGHT_BLOCKED";
      const second = appendLedger(ledger, directory);
      expect(first).not.toBe(second);
      expect(JSON.parse(readFileSync(first, "utf8")).phase).toBe("preflight");
      expect(JSON.parse(readFileSync(second, "utf8")).phase).toBe("failed");
      expect(readLedger(directory)).toHaveLength(2);
      expect(readLedger(directory).at(-1)?.phase).toBe("failed");
      expect(ledgerSummary(ledger)).toContain("MCP 版本：未核实");
    } finally {
      rmSync(directory, { recursive: true, force: true });
    }
  });

  test("同毫秒多次追加仍按真实追加顺序读取", () => {
    const directory = mkdtempSync(join(tmpdir(), "assemble-ledger-order-"));
    const clock = spyOn(Date, "now").mockReturnValue(1796000000000);
    try {
      const ledger = createLedger(report());
      for (let index = 0; index < 30; index += 1) {
        ledger.failureCode = `STAGE_${index}`;
        appendLedger(ledger, directory);
      }
      expect(readLedger(directory).map((entry) => entry.failureCode)).toEqual(
        Array.from({ length: 30 }, (_, index) => `STAGE_${index}`),
      );
    } finally {
      clock.mockRestore();
      rmSync(directory, { recursive: true, force: true });
    }
  });

  test("Git信息不可用时，失败回执仍能读取，不会阻断其他版本历史", () => {
    const directory = mkdtempSync(join(tmpdir(), "assemble-ledger-unknown-"));
    try {
      const unknown = report();
      unknown.source.commit = "";
      unknown.source.version = "";
      unknown.source.reasonCode = "SOURCE_UNAVAILABLE";
      unknown.ready = false;
      appendLedger(createLedger(unknown), directory);
      expect(readLedger(directory)).toHaveLength(1);
      expect(
        ledgerSummary(readLedger(directory)[0] as ReleaseLedger),
      ).toContain("候选版本未知");
      appendLedger(createLedger(report()), directory);
      expect(readLedger(directory)).toHaveLength(2);
    } finally {
      rmSync(directory, { recursive: true, force: true });
    }
  });

  test.each(["damaged", "future"])("%s账本显式拒绝，原文件保留", (problem) => {
    const directory = mkdtempSync(join(tmpdir(), "assemble-ledger-"));
    try {
      const file = appendLedger(createLedger(report()), directory);
      const data =
        problem === "damaged" ? "{" : JSON.stringify({ schemaVersion: 2 });
      writeFileSync(file, data);
      expect(() => readLedger(directory)).toThrow("RELEASE_LEDGER_INVALID");
      expect(readFileSync(file, "utf8")).toBe(data);
    } finally {
      rmSync(directory, { recursive: true, force: true });
    }
  });
});

test("工作流上传同目录构建回执，保持安装包公共根目录不变", () => {
  const workflow = Bun.YAML.parse(
    readFileSync(
      new URL("../../.github/workflows/release.yml", import.meta.url),
      "utf8",
    ),
  ) as {
    jobs: {
      desktop: {
        steps: {
          name?: string;
          run?: string;
          uses?: string;
          with?: { path?: string };
        }[];
      };
    };
  };
  const steps = workflow.jobs.desktop.steps;
  expect(steps.find((step) => step.name === "构建")?.run).toBe("bun run build");
  const paths = steps
    .find((step) => step.uses?.startsWith("actions/upload-artifact@"))
    ?.with?.path?.trim()
    .split(/\s+/);
  expect(paths).toContain("target/release/bundle/nsis/build-receipt.json");
  expect(paths).toContain("target/release/bundle/dmg/build-receipt.json");
  expect(
    paths?.every((path) => path.startsWith("target/release/bundle/")),
  ).toBe(true);
});
