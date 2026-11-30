// 预检只读取 Git 与 GitHub 的公开构建元数据；任何未知都不能当作发布成功。
import { spawnSync } from "node:child_process";
import { PRODUCTION_ORIGIN } from "./build-info.mts";

export const RELEASE_REPOSITORY = "puzzle-fuzzy/Assemble";
export type ReadCommand = (program: string, args: string[]) => string;
export type Workflow = "verify.yml" | "server.yml" | "release.yml";
export type CheckState =
  | "passed"
  | "missing"
  | "pending"
  | "failed"
  | "cancelled"
  | "invalid"
  | "unavailable";

export interface CheckedRun {
  id: number;
  attempt: number;
  commit: string;
  url: string;
  createdAt: string;
  status: string;
  conclusion: string | null;
}

export interface WorkflowCheck {
  workflow: Workflow;
  state: CheckState;
  run: CheckedRun | null;
  jobs: { name: string; status: string; conclusion: string | null }[];
  reason: string | null;
  reasonCode: string | null;
  artifactId?: number;
}

export interface PreflightReport {
  schemaVersion: 1;
  checkedAt: string;
  source: {
    repository: string;
    commit: string;
    version: string;
    serverOrigin: string;
    clean: boolean;
    fullHistory: boolean;
    remoteMatches: boolean;
    sourceConsistent: boolean;
    reasonCode: string | null;
  };
  checks: WorkflowCheck[];
  ready: boolean;
}

const REQUIRED_JOBS: Record<Workflow, readonly string[]> = {
  "verify.yml": ["macOS（arm64）", "Windows（x64）"],
  "server.yml": ["服务端镜像（linux/amd64）"],
  "release.yml": ["桌面端 macOS（arm64）", "桌面端 Windows（x64）"],
};
const WORKFLOWS = Object.keys(REQUIRED_JOBS) as Workflow[];
const SHA = /^[0-9a-f]{40}$/;
const STATUSES = new Set([
  "completed",
  "in_progress",
  "queued",
  "requested",
  "waiting",
  "pending",
]);
const CONCLUSIONS = new Set([
  "success",
  "failure",
  "cancelled",
  "timed_out",
  "action_required",
  "neutral",
  "skipped",
  "stale",
  "startup_failure",
]);

class MetadataError extends Error {
  constructor(
    readonly state: "invalid" | "unavailable",
    readonly reasonCode: string,
  ) {
    super(reasonCode);
  }
}

function reader(root: string): ReadCommand {
  return (program, args) => {
    if (program !== "git" && program !== "gh") throw new Error("READ_ONLY");
    const result = spawnSync(program, args, {
      cwd: root,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
      maxBuffer: 8 * 1024 * 1024,
      timeout: 30_000,
      windowsHide: true,
    });
    // 命令原始输出可能带本机路径或认证错误；只交给上层固定的错误类别。
    if (result.status !== 0 || typeof result.stdout !== "string") {
      throw new Error("READ_FAILED");
    }
    return result.stdout;
  };
}

function object(value: unknown): Record<string, unknown> {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    throw new MetadataError("invalid", "INVALID_METADATA");
  }
  return value as Record<string, unknown>;
}

function positive(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0;
}

function validState(status: unknown, conclusion: unknown): boolean {
  return (
    typeof status === "string" &&
    STATUSES.has(status) &&
    (conclusion === null ||
      (typeof conclusion === "string" && CONCLUSIONS.has(conclusion))) &&
    (status !== "completed" || conclusion !== null)
  );
}

function officialRemote(value: string): boolean {
  return /^(?:https:\/\/github\.com\/|git@github\.com:|ssh:\/\/git@github\.com\/)puzzle-fuzzy\/Assemble(?:\.git)?\/?$/i.test(
    value,
  );
}

function readSource(run: ReadCommand): PreflightReport["source"] {
  const source: PreflightReport["source"] = {
    repository: RELEASE_REPOSITORY,
    commit: "",
    version: "",
    serverOrigin: PRODUCTION_ORIGIN,
    clean: false,
    fullHistory: false,
    remoteMatches: false,
    sourceConsistent: false,
    reasonCode: "SOURCE_UNAVAILABLE",
  };
  try {
    const commit = run("git", ["rev-parse", "--verify", "HEAD"]).trim();
    if (!SHA.test(commit)) {
      source.reasonCode = "INVALID_SOURCE_COMMIT";
      return source;
    }
    source.commit = commit;
    source.clean = run("git", ["status", "--porcelain=v1"]).trim() === "";
    const shallow = run("git", ["rev-parse", "--is-shallow-repository"]).trim();
    if (shallow !== "true" && shallow !== "false") {
      source.reasonCode = "INVALID_SOURCE_HISTORY";
      return source;
    }
    source.fullHistory = shallow === "false";
    const countText = run("git", ["rev-list", "--count", "HEAD"]).trim();
    const count = Number(countText);
    if (!/^[1-9]\d*$/.test(countText) || !positive(count)) {
      source.reasonCode = "INVALID_SOURCE_VERSION";
      return source;
    }
    source.version = `0.1.${count}`;
    source.remoteMatches = officialRemote(
      run("git", ["remote", "get-url", "origin"]).trim(),
    );
    source.reasonCode = !source.clean
      ? "DIRTY_WORKTREE"
      : !source.fullHistory
        ? "SHALLOW_HISTORY"
        : !source.remoteMatches
          ? "UNEXPECTED_SOURCE_REMOTE"
          : null;
    source.sourceConsistent = source.reasonCode === null;
  } catch {
    source.reasonCode = "SOURCE_UNAVAILABLE";
  }
  return source;
}

function sourceMatches(
  before: PreflightReport["source"],
  after: PreflightReport["source"],
): boolean {
  return (
    after.reasonCode === null &&
    after.commit === before.commit &&
    after.version === before.version &&
    after.clean &&
    after.fullHistory &&
    after.remoteMatches
  );
}

function api(run: ReadCommand, path: string): unknown {
  let output: string;
  try {
    output = run("gh", ["api", "--hostname", "github.com", path]);
  } catch {
    throw new MetadataError("unavailable", "GITHUB_UNAVAILABLE");
  }
  try {
    if (output.length > 8 * 1024 * 1024) throw new Error("SIZE");
    return JSON.parse(output) as unknown;
  } catch {
    throw new MetadataError("invalid", "INVALID_METADATA");
  }
}

function pages(
  run: ReadCommand,
  path: string,
  key: "workflow_runs" | "jobs" | "artifacts",
): unknown[] {
  const all: unknown[] = [];
  let expected: number | undefined;
  for (let page = 1; page <= 10; page += 1) {
    const separator = path.endsWith("?") ? "" : "&";
    const data = object(
      api(run, `${path}${separator}per_page=100&page=${page}`),
    );
    const total = data.total_count;
    const items = data[key];
    if (
      typeof total !== "number" ||
      !Number.isSafeInteger(total) ||
      total < 0 ||
      total > 1000 ||
      !Array.isArray(items) ||
      items.length > 100 ||
      (expected !== undefined && total !== expected)
    ) {
      throw new MetadataError("invalid", "INCOMPLETE_METADATA");
    }
    expected = total;
    all.push(...items);
    if (all.length === total) return all;
    if (items.length !== 100 || all.length > total) {
      throw new MetadataError("invalid", "INCOMPLETE_METADATA");
    }
  }
  throw new MetadataError("invalid", "INCOMPLETE_METADATA");
}

function latestRun(
  records: unknown[],
  workflow: Workflow,
  commit: string,
): CheckedRun | null {
  const recordsByCommit = records.map(object);
  if (
    recordsByCommit.some(
      (item) => typeof item.head_sha !== "string" || !SHA.test(item.head_sha),
    )
  ) {
    throw new MetadataError("invalid", "INVALID_RUN");
  }
  const matching = recordsByCommit.filter((item) => item.head_sha === commit);
  const ordered = matching.map((item) => {
    if (
      !positive(item.id) ||
      typeof item.created_at !== "string" ||
      !Number.isFinite(Date.parse(item.created_at))
    ) {
      throw new MetadataError("invalid", "INVALID_RUN");
    }
    return {
      item,
      id: item.id,
      createdAt: new Date(item.created_at).toISOString(),
    };
  });
  ordered.sort(
    (left, right) =>
      Date.parse(right.createdAt) - Date.parse(left.createdAt) ||
      right.id - left.id,
  );
  if (new Set(ordered.map((item) => item.id)).size !== ordered.length) {
    throw new MetadataError("invalid", "INVALID_RUN");
  }
  const selected = ordered[0];
  if (!selected) return null;
  const { item } = selected;
  const path = item.path;
  const allowedEvents =
    workflow === "release.yml" ? ["push", "workflow_dispatch"] : ["push"];
  if (
    !positive(item.run_attempt) ||
    typeof path !== "string" ||
    path.split("@")[0] !== `.github/workflows/${workflow}` ||
    !allowedEvents.includes(String(item.event)) ||
    object(item.repository).full_name !== RELEASE_REPOSITORY ||
    object(item.head_repository).full_name !== RELEASE_REPOSITORY ||
    !validState(item.status, item.conclusion)
  ) {
    throw new MetadataError("invalid", "INVALID_RUN");
  }
  return {
    id: selected.id,
    attempt: item.run_attempt,
    commit,
    url: `https://github.com/${RELEASE_REPOSITORY}/actions/runs/${selected.id}`,
    createdAt: selected.createdAt,
    status: item.status as string,
    conclusion: item.conclusion as string | null,
  };
}

function rejected(
  check: WorkflowCheck,
  state: CheckState,
  reasonCode: string,
  reason: string,
): WorkflowCheck {
  return { ...check, state, reasonCode, reason };
}

function workflowCheck(
  run: ReadCommand,
  workflow: Workflow,
  commit: string,
): WorkflowCheck {
  let check: WorkflowCheck = {
    workflow,
    state: "missing",
    run: null,
    jobs: [],
    reason: null,
    reasonCode: null,
  };
  try {
    const base = `repos/${RELEASE_REPOSITORY}/actions`;
    check.run = latestRun(
      pages(
        run,
        `${base}/workflows/${workflow}/runs?head_sha=${commit}`,
        "workflow_runs",
      ),
      workflow,
      commit,
    );
    if (!check.run) {
      return rejected(
        check,
        "missing",
        "RUN_MISSING",
        "该提交尚无工作流记录。",
      );
    }
    if (check.run.status !== "completed") {
      return rejected(check, "pending", "RUN_PENDING", "最新运行尚未完成。");
    }
    if (check.run.conclusion !== "success") {
      return rejected(
        check,
        check.run.conclusion === "cancelled" ? "cancelled" : "failed",
        "RUN_NOT_SUCCESSFUL",
        "最新运行未成功，不能使用此前的成功记录。",
      );
    }
    const jobs = pages(
      run,
      `${base}/runs/${check.run.id}/attempts/${check.run.attempt}/jobs?`,
      "jobs",
    ).map(object);
    for (const name of REQUIRED_JOBS[workflow]) {
      const matches = jobs.filter((job) => job.name === name);
      const job = matches[0];
      if (
        matches.length !== 1 ||
        !job ||
        job.run_id !== check.run.id ||
        job.run_attempt !== check.run.attempt ||
        job.head_sha !== commit ||
        !validState(job.status, job.conclusion)
      ) {
        return rejected(
          check,
          "invalid",
          "REQUIRED_JOB_INVALID",
          "当前运行轮次缺少唯一且身份一致的必需任务，请重新运行完整工作流。",
        );
      }
      check.jobs.push({
        name,
        status: job.status as string,
        conclusion: job.conclusion as string | null,
      });
    }
    if (
      check.jobs.some(
        (job) => job.status !== "completed" || job.conclusion !== "success",
      )
    ) {
      return rejected(
        check,
        "failed",
        "REQUIRED_JOB_NOT_SUCCESSFUL",
        "至少一个必需任务未成功。",
      );
    }
    if (workflow === "release.yml") {
      const artifacts = pages(
        run,
        `${base}/runs/${check.run.id}/artifacts?`,
        "artifacts",
      )
        .map(object)
        .filter((item) => item.name === "assemble-windows-x64");
      const artifact = artifacts[0];
      if (artifacts.length !== 1 || !artifact || !positive(artifact.id)) {
        return rejected(
          check,
          "invalid",
          "INSTALLER_ARTIFACT_INVALID",
          "Windows 安装包产物缺失或存在同名歧义。",
        );
      }
      const owner = object(artifact.workflow_run);
      if (
        artifact.expired !== false ||
        !positive(artifact.size_in_bytes) ||
        owner.id !== check.run.id ||
        owner.head_sha !== commit ||
        !positive(owner.repository_id) ||
        owner.head_repository_id !== owner.repository_id
      ) {
        return rejected(
          check,
          "invalid",
          "INSTALLER_ARTIFACT_UNUSABLE",
          "Windows 安装包产物已过期或归属不一致。",
        );
      }
      check.artifactId = artifact.id;
    }
    check = { ...check, state: "passed" };
    return check;
  } catch (error) {
    return rejected(
      check,
      error instanceof MetadataError ? error.state : "invalid",
      error instanceof MetadataError ? error.reasonCode : "INVALID_METADATA",
      error instanceof MetadataError && error.state === "unavailable"
        ? "无法读取 GitHub 构建元数据，请恢复连接或授权后重试。"
        : "GitHub 构建元数据不完整或身份不一致。",
    );
  }
}

export function collectPreflight(options: {
  root: string;
  run?: ReadCommand;
}): PreflightReport {
  const run = options.run ?? reader(options.root);
  const source = readSource(run);
  const checks = SHA.test(source.commit)
    ? WORKFLOWS.map((workflow) => workflowCheck(run, workflow, source.commit))
    : WORKFLOWS.map((workflow) =>
        rejected(
          {
            workflow,
            state: "unavailable",
            run: null,
            jobs: [],
            reason: null,
            reasonCode: null,
          },
          "unavailable",
          "SOURCE_UNAVAILABLE",
          "无法确定本机提交，未查询工作流。",
        ),
      );
  if (source.reasonCode === null && !sourceMatches(source, readSource(run))) {
    source.sourceConsistent = false;
    source.reasonCode = "SOURCE_CHANGED";
  }
  return {
    schemaVersion: 1,
    checkedAt: new Date().toISOString(),
    source,
    checks,
    ready:
      source.reasonCode === null &&
      checks.every((check) => check.state === "passed"),
  };
}

export function assertPreflight(report: PreflightReport): void {
  if (
    !report.ready ||
    report.schemaVersion !== 1 ||
    report.source.repository !== RELEASE_REPOSITORY ||
    report.source.serverOrigin !== PRODUCTION_ORIGIN ||
    !SHA.test(report.source.commit) ||
    !/^0\.1\.[1-9]\d*$/.test(report.source.version) ||
    !report.source.clean ||
    !report.source.fullHistory ||
    !report.source.remoteMatches ||
    !report.source.sourceConsistent ||
    report.source.reasonCode !== null ||
    report.checks.length !== WORKFLOWS.length ||
    WORKFLOWS.some(
      (workflow) =>
        report.checks.filter((check) => {
          if (
            check.workflow !== workflow ||
            check.state !== "passed" ||
            check.reason !== null ||
            check.reasonCode !== null ||
            !check.run ||
            check.run.commit !== report.source.commit ||
            check.run.status !== "completed" ||
            check.run.conclusion !== "success" ||
            !positive(check.run.id) ||
            !positive(check.run.attempt) ||
            check.jobs.length !== REQUIRED_JOBS[workflow].length ||
            (workflow === "release.yml" && !positive(check.artifactId))
          ) {
            return false;
          }
          return REQUIRED_JOBS[workflow].every(
            (name) =>
              check.jobs.filter(
                (job) =>
                  job.name === name &&
                  job.status === "completed" &&
                  job.conclusion === "success",
              ).length === 1,
          );
        }).length !== 1,
    )
  ) {
    throw new Error(
      "RELEASE_PREFLIGHT_FAILED: 发布预检未通过，请查看安全回执。",
    );
  }
}

export function assertSourceUnchanged(
  root: string,
  report: PreflightReport,
  run: ReadCommand = reader(root),
): void {
  assertPreflight(report);
  if (!sourceMatches(report.source, readSource(run))) {
    throw new Error("RELEASE_SOURCE_CHANGED: 预检后源码或仓库状态发生变化。");
  }
}
