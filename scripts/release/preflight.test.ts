import { describe, expect, test } from "bun:test";
import {
  assertPreflight,
  assertSourceUnchanged,
  collectPreflight,
  RELEASE_REPOSITORY,
  type ReadCommand,
  type Workflow,
} from "./preflight.ts";

const COMMIT = "ea2a5079e430d9aa0d7deb42e9f74c9998d6228a";
const OTHER = "873131d7560762505fdea49e542a3da23d3d899d";
const NAMES: Record<Workflow, string[]> = {
  "verify.yml": ["macOS（arm64）", "Windows（x64）"],
  "server.yml": ["服务端镜像（linux/amd64）"],
  "release.yml": ["桌面端 macOS（arm64）", "桌面端 Windows（x64）"],
};
const IDS: Record<Workflow, number> = {
  "verify.yml": 10,
  "server.yml": 20,
  "release.yml": 30,
};

function workflowRun(
  workflow: Workflow,
  overrides: Record<string, unknown> = {},
) {
  return {
    id: IDS[workflow],
    head_sha: COMMIT,
    run_attempt: 1,
    created_at: "2026-11-30T00:00:00Z",
    status: "completed",
    conclusion: "success",
    event: workflow === "release.yml" ? "workflow_dispatch" : "push",
    path: `.github/workflows/${workflow}`,
    repository: { full_name: RELEASE_REPOSITORY },
    head_repository: { full_name: RELEASE_REPOSITORY },
    ...overrides,
  };
}

function fixture() {
  const state = {
    commit: COMMIT,
    dirty: "",
    shallow: "false",
    count: "431",
    remote: "https://github.com/puzzle-fuzzy/Assemble.git",
    runs: {
      "verify.yml": [workflowRun("verify.yml")],
      "server.yml": [workflowRun("server.yml")],
      "release.yml": [workflowRun("release.yml")],
    } as Record<Workflow, Record<string, unknown>[]>,
    jobs: Object.fromEntries(
      (Object.keys(IDS) as Workflow[]).map((workflow) => [
        IDS[workflow],
        NAMES[workflow].map((name) => ({
          name,
          run_id: IDS[workflow],
          run_attempt: 1,
          head_sha: COMMIT,
          status: "completed",
          conclusion: "success",
        })),
      ]),
    ) as Record<number, Record<string, unknown>[]>,
    artifacts: [
      {
        id: 100,
        name: "assemble-windows-x64",
        expired: false,
        size_in_bytes: 4096,
        workflow_run: {
          id: 30,
          head_sha: COMMIT,
          repository_id: 7,
          head_repository_id: 7,
        },
      },
    ] as Record<string, unknown>[],
  };
  const calls: { program: string; args: string[] }[] = [];
  const run: ReadCommand = (program, args) => {
    calls.push({ program, args });
    if (program === "git") {
      switch (args.join(" ")) {
        case "rev-parse --verify HEAD":
          return state.commit;
        case "status --porcelain=v1":
          return state.dirty;
        case "rev-parse --is-shallow-repository":
          return state.shallow;
        case "rev-list --count HEAD":
          return state.count;
        case "remote get-url origin":
          return state.remote;
      }
    }
    if (program === "gh") {
      expect(args.slice(0, 3)).toEqual(["api", "--hostname", "github.com"]);
      const url = new URL(`https://api.github.com/${args[3]}`);
      expect(
        url.pathname.startsWith(`/repos/${RELEASE_REPOSITORY}/actions/`),
      ).toBe(true);
      expect(url.searchParams.get("per_page")).toBe("100");
      const page = Number(url.searchParams.get("page"));
      let key: "workflow_runs" | "jobs" | "artifacts";
      let items: Record<string, unknown>[];
      const workflow =
        /\/workflows\/(verify\.yml|server\.yml|release\.yml)\/runs$/.exec(
          url.pathname,
        )?.[1] as Workflow | undefined;
      const jobs = /\/runs\/(\d+)\/attempts\/(\d+)\/jobs$/.exec(url.pathname);
      if (workflow) {
        expect(url.searchParams.get("head_sha")).toBe(COMMIT);
        expect(url.searchParams.has("status")).toBe(false);
        key = "workflow_runs";
        items = state.runs[workflow];
      } else if (jobs) {
        key = "jobs";
        items = state.jobs[Number(jobs[1])] ?? [];
      } else if (url.pathname.endsWith("/runs/30/artifacts")) {
        key = "artifacts";
        items = state.artifacts;
      } else {
        throw new Error("UNEXPECTED_ENDPOINT");
      }
      return JSON.stringify({
        total_count: items.length,
        [key]: items.slice((page - 1) * 100, page * 100),
      });
    }
    throw new Error("UNEXPECTED_COMMAND");
  };
  return {
    state,
    calls,
    run,
    collect: () => collectPreflight({ root: "/unused", run }),
  };
}

describe("发布前的只读预检", () => {
  test("同一提交的三个流程及必需平台成功，回执只保留安全身份", () => {
    const f = fixture();
    f.state.jobs[30].push({
      name: "挂到发布页",
      status: "completed",
      conclusion: "skipped",
    });
    const report = f.collect();
    expect(report.ready).toBe(true);
    expect(report.source).toEqual({
      repository: RELEASE_REPOSITORY,
      commit: COMMIT,
      version: "0.1.431",
      serverOrigin: "https://as.yxswy.com",
      clean: true,
      fullHistory: true,
      remoteMatches: true,
      sourceConsistent: true,
      reasonCode: null,
    });
    expect(report.checks.map((check) => check.state)).toEqual([
      "passed",
      "passed",
      "passed",
    ]);
    expect(report.checks[2].artifactId).toBe(100);
    expect(() => assertPreflight(report)).not.toThrow();
    expect(() => assertSourceUnchanged("/unused", report, f.run)).not.toThrow();
    expect(
      f.calls.every((call) => call.program === "git" || call.program === "gh"),
    ).toBe(true);
    expect(
      f.calls
        .filter((call) => call.program === "gh")
        .every((call) => call.args[0] === "api"),
    ).toBe(true);
  });

  test.each([
    ["failure", "completed", "failed"],
    ["cancelled", "completed", "cancelled"],
    [null, "queued", "pending"],
    [null, "in_progress", "pending"],
  ] as const)("较新的 %s/%s 阻止旧成功回退", (conclusion, status, expected) => {
    const f = fixture();
    f.state.runs["verify.yml"].unshift(
      workflowRun("verify.yml", {
        id: 11,
        created_at: "2026-11-30T01:00:00Z",
        conclusion,
        status,
      }),
    );
    const report = f.collect();
    expect(report.ready).toBe(false);
    expect(report.checks[0].state).toBe(expected);
    expect(report.checks[0].run?.id).toBe(11);
    expect(() => assertPreflight(report)).toThrow("RELEASE_PREFLIGHT_FAILED");
  });

  test("同秒按运行标识确定顺序，不混入其他提交或按更新时间挑旧成功", () => {
    const f = fixture();
    f.state.runs["verify.yml"] = [
      workflowRun("verify.yml", {
        id: 99,
        head_sha: OTHER,
        created_at: "2026-12-01T00:00:00Z",
      }),
      workflowRun("verify.yml", { id: 10, updated_at: "2026-12-02T00:00:00Z" }),
      workflowRun("verify.yml", { id: 11, conclusion: "failure" }),
    ];
    expect(f.collect().checks[0].run?.id).toBe(11);
  });

  test("查询分页后才选择最新运行，不能受首屏旧成功影响", () => {
    const f = fixture();
    f.state.runs["verify.yml"] = Array.from({ length: 100 }, (_, index) =>
      workflowRun("verify.yml", { id: index + 100 }),
    );
    f.state.runs["verify.yml"].push(
      workflowRun("verify.yml", {
        id: 500,
        created_at: "2026-11-30T01:00:00Z",
        conclusion: "failure",
      }),
    );
    expect(f.collect().checks[0].run?.id).toBe(500);
    expect(
      f.calls.some(
        (call) =>
          call.args[3]?.includes("verify.yml/runs") &&
          call.args[3].endsWith("page=2"),
      ),
    ).toBe(true);
  });

  test("没有工作流时明确缺失，未知的成功结构不能放行", () => {
    const f = fixture();
    f.state.runs["server.yml"] = [];
    expect(f.collect().checks[1].state).toBe("missing");
    f.state.runs["server.yml"] = [
      workflowRun("server.yml", { status: "unknown" }),
    ];
    expect(f.collect().checks[1].state).toBe("invalid");
  });

  test.each([
    { path: ".github/workflows/other.yml" },
    { head_repository: { full_name: "someone/Assemble" } },
    { repository: { full_name: "someone/Assemble" } },
    { event: "pull_request" },
    { run_attempt: 0 },
    { created_at: "invalid" },
  ])("工作流来源与轮次必须可核对：%j", (overrides) => {
    const f = fixture();
    f.state.runs["verify.yml"] = [workflowRun("verify.yml", overrides)];
    expect(f.collect().checks[0].state).toBe("invalid");
  });

  test.each([
    { conclusion: "failure" },
    { conclusion: "skipped" },
    { status: "queued", conclusion: null },
    { head_sha: OTHER },
    { run_id: 999 },
    { run_attempt: 2 },
  ])("run 成功不能代替必需 Windows 任务：%j", (overrides) => {
    const f = fixture();
    Object.assign(f.state.jobs[10][1], overrides);
    expect(f.collect().ready).toBe(false);
  });

  test("缺平台或同名任务歧义都拒绝，不能只寻找一个绿任务", () => {
    const f = fixture();
    const windows = f.state.jobs[10].pop();
    expect(f.collect().checks[0].reasonCode).toBe("REQUIRED_JOB_INVALID");
    if (!windows) throw new Error("FIXTURE");
    f.state.jobs[10].push(windows, { ...windows, conclusion: "failure" });
    expect(f.collect().checks[0].reasonCode).toBe("REQUIRED_JOB_INVALID");
  });

  test("当前轮次不能使用旧轮次平台结果，完整重跑后才能通过", () => {
    const f = fixture();
    f.state.runs["verify.yml"][0].run_attempt = 2;
    expect(f.collect().checks[0].state).toBe("invalid");
    for (const job of f.state.jobs[10]) job.run_attempt = 2;
    expect(f.collect().checks[0].state).toBe("passed");
    expect(
      f.calls.some((call) => call.args[3]?.includes("runs/10/attempts/2/jobs")),
    ).toBe(true);
  });

  test.each([
    { expired: true },
    { size_in_bytes: 0 },
    {
      workflow_run: {
        id: 999,
        head_sha: COMMIT,
        repository_id: 7,
        head_repository_id: 7,
      },
    },
    {
      workflow_run: {
        id: 30,
        head_sha: OTHER,
        repository_id: 7,
        head_repository_id: 7,
      },
    },
    {
      workflow_run: {
        id: 30,
        head_sha: COMMIT,
        repository_id: 7,
        head_repository_id: 8,
      },
    },
  ])("安装包仍需核对过期、容量与所属：%j", (overrides) => {
    const f = fixture();
    Object.assign(f.state.artifacts[0], overrides);
    const report = f.collect();
    expect(report.ready).toBe(false);
    expect(report.checks[2].reasonCode).toBe("INSTALLER_ARTIFACT_UNUSABLE");
  });

  test("安装包缺失或同名都拒绝，不回退其他工作流产物", () => {
    const f = fixture();
    f.state.artifacts.push({ ...f.state.artifacts[0], id: 101 });
    expect(f.collect().checks[2].reasonCode).toBe("INSTALLER_ARTIFACT_INVALID");
    f.state.artifacts = [];
    expect(f.collect().checks[2].reasonCode).toBe("INSTALLER_ARTIFACT_INVALID");
  });

  test.each([
    { dirty: " M private-name.txt" },
    { shallow: "true" },
    { shallow: "unknown" },
    { count: "0" },
    { count: "1.5" },
    { count: "9007199254740992" },
    { remote: "https://secret@example.test/Assemble.git" },
  ])("本机源不满足条件，即使 CI 全绿也拒绝：%j", (overrides) => {
    const f = fixture();
    Object.assign(f.state, overrides);
    const report = f.collect();
    expect(report.ready).toBe(false);
    expect(() => assertPreflight(report)).toThrow("RELEASE_PREFLIGHT_FAILED");
    expect(JSON.stringify(report)).not.toContain("private-name");
    expect(JSON.stringify(report)).not.toContain("secret@");
  });

  test.each([
    "git@github.com:puzzle-fuzzy/Assemble.git",
    "ssh://git@github.com/puzzle-fuzzy/Assemble.git",
    "https://github.com/puzzle-fuzzy/Assemble",
  ])("官方仓库的常用只读来源格式可通过：%s", (remote) => {
    const f = fixture();
    f.state.remote = remote;
    expect(f.collect().source.remoteMatches).toBe(true);
  });

  test("无效提交时不发送 GitHub 请求，也不在回执复述原文", () => {
    const f = fixture();
    f.state.commit = "secret-output";
    const report = f.collect();
    expect(report.ready).toBe(false);
    expect(report.source.reasonCode).toBe("INVALID_SOURCE_COMMIT");
    expect(f.calls.some((call) => call.program === "gh")).toBe(false);
    expect(JSON.stringify(report)).not.toContain("secret-output");
  });

  test("GitHub 读取失败和损坏响应使用固定原因，不复述认证错误原文", () => {
    const f = fixture();
    const failed = collectPreflight({
      root: "/unused",
      run: (program, args) => {
        if (program === "gh")
          throw new Error("Bearer sensitive-value at /private/path");
        return f.run(program, args);
      },
    });
    expect(failed.checks.every((check) => check.state === "unavailable")).toBe(
      true,
    );
    expect(JSON.stringify(failed)).not.toContain("sensitive-value");
    const broken = collectPreflight({
      root: "/unused",
      run: (program, args) =>
        program === "gh" ? "not json secret-value" : f.run(program, args),
    });
    expect(broken.checks.every((check) => check.state === "invalid")).toBe(
      true,
    );
    expect(JSON.stringify(broken)).not.toContain("secret-value");
  });

  test("分页响应不完整或数量变化时不把局部成功当完整证据", () => {
    const f = fixture();
    const report = collectPreflight({
      root: "/unused",
      run: (program, args) => {
        if (program === "gh" && args[3]?.includes("server.yml/runs")) {
          return JSON.stringify({
            total_count: 2,
            workflow_runs: f.state.runs["server.yml"],
          });
        }
        return f.run(program, args);
      },
    });
    expect(report.checks[1].reasonCode).toBe("INCOMPLETE_METADATA");
    expect(report.ready).toBe(false);
  });

  test("查询期间源码变化会撤销可发布状态", () => {
    const f = fixture();
    const report = collectPreflight({
      root: "/unused",
      run: (program, args) => {
        const result = f.run(program, args);
        if (program === "gh") f.state.dirty = "?? concurrent-work.txt";
        return result;
      },
    });
    expect(report.source.reasonCode).toBe("SOURCE_CHANGED");
    expect(report.source.sourceConsistent).toBe(false);
    expect(report.ready).toBe(false);
  });

  test.each([
    { commit: OTHER },
    { dirty: " M changed.txt" },
    { shallow: "true" },
    { count: "432" },
    { remote: "git@example.test:other/Assemble.git" },
  ])("执行阶段重新核对源码，变化则拒绝：%j", (overrides) => {
    const f = fixture();
    const report = f.collect();
    Object.assign(f.state, overrides);
    expect(() => assertSourceUnchanged("/unused", report, f.run)).toThrow(
      "RELEASE_SOURCE_CHANGED",
    );
  });

  test("上层误改 ready 不能跳过失败检查或重复替换工作流", () => {
    const f = fixture();
    const report = f.collect();
    report.checks[0].state = "failed";
    expect(() => assertPreflight(report)).toThrow("RELEASE_PREFLIGHT_FAILED");
    report.checks[0] = report.checks[1];
    expect(() => assertPreflight(report)).toThrow("RELEASE_PREFLIGHT_FAILED");
  });

  test("重复运行标识不能让数组顺序选择此前的成功轮次", () => {
    const f = fixture();
    f.state.runs["verify.yml"].push(
      workflowRun("verify.yml", { conclusion: "failure", run_attempt: 2 }),
    );
    expect(f.collect().checks[0].state).toBe("invalid");
  });

  test("Git 失败不泄露错误内容，且不会向 GitHub 发送不确定的提交", () => {
    let githubCalled = false;
    const report = collectPreflight({
      root: "/unused",
      run: (program) => {
        if (program === "gh") githubCalled = true;
        throw new Error("secret-local-path");
      },
    });
    expect(report.source.reasonCode).toBe("SOURCE_UNAVAILABLE");
    expect(githubCalled).toBe(false);
    expect(JSON.stringify(report)).not.toContain("secret-local-path");
  });

  test("可发布断言同时核验结构，不能只改 ready 或 passed 放行", () => {
    const f = fixture();
    const report = f.collect();
    report.checks[0].run = null;
    expect(() => assertPreflight(report)).toThrow("RELEASE_PREFLIGHT_FAILED");
    const another = f.collect();
    another.checks[2].artifactId = undefined;
    expect(() => assertPreflight(another)).toThrow("RELEASE_PREFLIGHT_FAILED");
  });
});
