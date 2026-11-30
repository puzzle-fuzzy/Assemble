// 显式运行才启动隐藏的开发 WebView；--build-only 仅编译，不创建窗口或访问钥匙串。
import { spawn } from "node:child_process";
import { mkdir, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../..", import.meta.url));
const target = process.env.CARGO_TARGET_DIR ?? join(root, "target");
const args = process.argv.slice(2);
if (
  process.platform !== "darwin" ||
  args.some((arg) => arg !== "--build-only")
) {
  throw new Error(
    "用法：在 macOS 运行 bun scripts/acceptance/planner-sync-smoke.ts [--build-only]",
  );
}
const environment = Object.fromEntries(
  Object.entries(process.env).filter(([key]) => !key.startsWith("ASSEMBLE_")),
);
environment.CARGO_TARGET_DIR = target;

function command(program: string, arguments_: string[], cwd = root) {
  const child = spawn(program, arguments_, {
    cwd,
    env: environment,
    stdio: ["ignore", "pipe", "pipe"],
  });
  let stdout = "";
  let stderr = "";
  child.stdout.setEncoding("utf8").on("data", (chunk: string) => {
    stdout += chunk;
  });
  child.stderr.setEncoding("utf8").on("data", (chunk: string) => {
    stderr += chunk;
  });
  const done = new Promise<number>((resolve, reject) => {
    child.on("error", reject);
    child.on("close", (code) => resolve(code ?? -1));
  });
  return { child, done, output: () => ({ stdout, stderr }) };
}

async function freePort(): Promise<number> {
  const server = createServer();
  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const address = server.address();
  if (!address || typeof address === "string")
    throw new Error("SMOKE_PORT_UNAVAILABLE");
  await new Promise<void>((resolve, reject) =>
    server.close((error) => (error ? reject(error) : resolve())),
  );
  return address.port;
}

async function untilReady(origin: string, alive: () => boolean): Promise<void> {
  const deadline = Date.now() + 20_000;
  while (Date.now() < deadline && alive()) {
    const response = await fetch(`${origin}/planner-sync-smoke.html`, {
      signal: AbortSignal.timeout(500),
    }).catch(() => null);
    if (response?.ok) return;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error("SMOKE_FRONTEND_UNAVAILABLE");
}

const build = command("cargo", [
  "build",
  "-p",
  "assemble-desktop",
  "--example",
  "planner-sync-smoke",
]);
if ((await build.done) !== 0) {
  process.stderr.write(build.output().stderr);
  throw new Error("SMOKE_BUILD_FAILED");
}
if (args.includes("--build-only")) {
  console.log("隔离示例已构建；未启动窗口、登录、通知或钥匙串操作。");
} else {
  const area = join(
    root,
    ".artifacts/planner-sync-smoke",
    new Date().toISOString().replaceAll(":", "-"),
  );
  await mkdir(area, { recursive: true });
  const port = await freePort();
  const origin = `http://127.0.0.1:${port}`;
  const frontend = command(
    "bun",
    [
      "x",
      "vite",
      "--host",
      "127.0.0.1",
      "--port",
      String(port),
      "--strictPort",
    ],
    join(root, "apps/desktop"),
  );
  let frontendAlive = true;
  void frontend.done.finally(() => {
    frontendAlive = false;
  });
  let app: ReturnType<typeof command> | undefined;
  try {
    await untilReady(origin, () => frontendAlive);
    app = command(join(target, "debug/examples/planner-sync-smoke"), [origin]);
    const timer = setTimeout(() => app?.child.kill("SIGTERM"), 60_000);
    let code: number;
    try {
      code = await app.done;
    } finally {
      clearTimeout(timer);
    }
    await writeFile(
      join(area, "app.log"),
      `${app.output().stdout}\n${app.output().stderr}`,
      { mode: 0o600 },
    );
    const lines = app
      .output()
      .stdout.split("\n")
      .filter((line) => line.startsWith("{"));
    const report = JSON.parse(lines.at(-1) ?? "null") as {
      passed?: unknown;
      step?: unknown;
      checks?: unknown;
    } | null;
    if (
      code !== 0 ||
      report?.passed !== true ||
      report.step !== "complete" ||
      report.checks !== 10
    ) {
      throw new Error("SMOKE_NATIVE_CHECK_FAILED");
    }
    await writeFile(
      join(area, "result.json"),
      `${JSON.stringify({ schemaVersion: 1, observedAt: new Date().toISOString(), scope: "isolated-native-planner-sync-and-snapshot-order", ...report }, null, 2)}\n`,
      { mode: 0o600 },
    );
    console.log(`隔离原生同步与快照顺序验收通过：10 项；结果在 ${area}`);
  } finally {
    if (app && app.child.exitCode === null) app.child.kill("SIGTERM");
    frontend.child.kill("SIGTERM");
    await frontend.done;
    await writeFile(
      join(area, "frontend.log"),
      `${frontend.output().stdout}\n${frontend.output().stderr}`,
      { mode: 0o600 },
    );
  }
}
