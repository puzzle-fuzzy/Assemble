// 显式运行的隔离 Wry 与实际服务端启动验收；不登录、不访问正式目录或系统钥匙串。
import { spawn } from "node:child_process";
import {
  chmod,
  mkdir,
  mkdtemp,
  readFile,
  rm,
  writeFile,
} from "node:fs/promises";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../..", import.meta.url));
const args = process.argv.slice(2);
if (process.platform !== "darwin" || args.some((arg) => arg !== "--build-only"))
  throw new Error(
    "在 macOS 运行 bun scripts/acceptance/transfer-metrics-smoke.ts [--build-only]",
  );
const environment = Object.fromEntries(
  Object.entries(process.env).filter(([key]) => !key.startsWith("ASSEMBLE_")),
);
environment.RUST_LOG = "info";
const target = process.env.CARGO_TARGET_DIR ?? join(root, "target");

function command(
  program: string,
  parameters: string[],
  cwd = root,
  extra: Record<string, string> = {},
) {
  const child = spawn(program, parameters, {
    cwd,
    env: { ...environment, ...extra },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let stdout = "";
  let stderr = "";
  child.stdout.setEncoding("utf8").on("data", (part: string) => {
    stdout = (stdout + part).slice(-1_048_576);
  });
  child.stderr.setEncoding("utf8").on("data", (part: string) => {
    stderr = (stderr + part).slice(-1_048_576);
  });
  const done = new Promise<number>((resolve, reject) => {
    child.on("error", reject);
    child.on("close", (code) => resolve(code ?? -1));
  });
  return { child, done, output: () => ({ stdout, stderr }) };
}
type Running = ReturnType<typeof command>;

async function bounded(done: Promise<number>, milliseconds: number) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([
      done,
      new Promise<null>((resolve) => {
        timer = setTimeout(() => resolve(null), milliseconds);
      }),
    ]);
  } finally {
    clearTimeout(timer);
  }
}

async function stop(process: Running | undefined) {
  if (
    !process ||
    process.child.exitCode !== null ||
    process.child.signalCode !== null
  )
    return;
  process.child.kill("SIGTERM");
  const code = await bounded(process.done, 5000);
  if (code === null) {
    process.child.kill("SIGKILL");
    await process.done;
  }
}

async function port() {
  const listener = createServer();
  await new Promise<void>((resolve, reject) => {
    listener.once("error", reject);
    listener.listen(0, "127.0.0.1", resolve);
  });
  const address = listener.address();
  if (!address || typeof address === "string")
    throw new Error("SMOKE_PORT_FAILED");
  await new Promise<void>((resolve, reject) =>
    listener.close((error) => (error ? reject(error) : resolve())),
  );
  return address.port;
}

async function ready(origin: string, path: string, running: Running) {
  const deadline = Date.now() + 20_000;
  while (
    Date.now() < deadline &&
    running.child.exitCode === null &&
    running.child.signalCode === null
  ) {
    const response = await fetch(`${origin}${path}`, {
      signal: AbortSignal.timeout(500),
    }).catch(() => null);
    if (response?.status === 200) return;
    await Bun.sleep(50);
  }
  throw new Error("SMOKE_PROCESS_NOT_READY");
}

for (const parameters of [
  ["build", "-p", "assemble-server", "--bin", "assemble-server"],
  ["build", "-p", "assemble-desktop", "--example", "transfer-metrics-smoke"],
]) {
  const build = command("cargo", parameters);
  if ((await build.done) !== 0) throw new Error("SMOKE_BUILD_FAILED");
}
if (args.includes("--build-only")) {
  console.log("隔离指标宿主和服务端已构建，未启动应用。");
} else {
  const temporary = await mkdtemp(join(tmpdir(), "assemble-transfer-metrics-"));
  const area = join(
    root,
    ".artifacts/transfer-metrics-smoke",
    new Date().toISOString().replaceAll(":", "-"),
  );
  await mkdir(area, { recursive: true, mode: 0o700 });
  await chmod(area, 0o700);
  let server: Running | undefined;
  let frontend: Running | undefined;
  let native: Running | undefined;
  let result: Record<string, unknown> | undefined;
  let screenLocked: boolean | null = null;
  try {
    const serverOrigin = `http://127.0.0.1:${await port()}`;
    server = command(join(target, "debug/assemble-server"), ["serve"], root, {
      ASSEMBLE_DATA_DIR: join(temporary, "server"),
      ASSEMBLE_ADDR: serverOrigin.slice(7),
      ASSEMBLE_PUBLIC_ORIGIN: serverOrigin,
    });
    await ready(serverOrigin, "/readyz", server);
    const health = await fetch(`${serverOrigin}/healthz`);
    const anonymous = await fetch(`${serverOrigin}/v1/devices`);
    if (health.status !== 200 || anonymous.status !== 401)
      throw new Error("SMOKE_SERVER_BOUNDARY_FAILED");
    const frontendOrigin = `http://127.0.0.1:${await port()}`;
    frontend = command(
      "bun",
      [
        "x",
        "vite",
        "--host",
        "127.0.0.1",
        "--port",
        new URL(frontendOrigin).port,
        "--strictPort",
      ],
      join(root, "apps/desktop"),
    );
    await ready(frontendOrigin, "/transfer-metrics-smoke.html", frontend);
    const nativeData = join(temporary, "native");
    await mkdir(nativeData, { mode: 0o700 });
    const screen = command("swift", [
      "-e",
      'import CoreGraphics; if let session = CGSessionCopyCurrentDictionary() as? [String: Any] { print((session["CGSSessionScreenIsLocked"] as? Bool) == true ? "locked" : "unlocked") } else { print("unknown") }',
    ]);
    if ((await screen.done) === 0) {
      const state = screen.output().stdout.trim();
      screenLocked =
        state === "locked" ? true : state === "unlocked" ? false : null;
    }
    native = command(join(target, "debug/examples/transfer-metrics-smoke"), [
      frontendOrigin,
      serverOrigin,
      nativeData,
    ]);
    const code = await bounded(native.done, 50_000);
    if (code === null) throw new Error("SMOKE_NATIVE_TIMEOUT");
    const report = JSON.parse(
      native
        .output()
        .stdout.split("\n")
        .filter((line) => line.startsWith("{"))
        .at(-1) ?? "null",
    ) as {
      passed?: boolean;
      views?: unknown[];
      localLogStarted?: boolean;
    } | null;
    if (
      code !== 0 ||
      !report?.passed ||
      report.views?.length !== 2 ||
      !report.localLogStarted
    )
      throw new Error("SMOKE_NATIVE_CHECK_FAILED");
    const localLog = await readFile(join(nativeData, "logs/desktop.log"));
    if (
      localLog.length > 1_048_576 ||
      localLog.includes("blocked-log-directory")
    )
      throw new Error("SMOKE_LOG_BOUNDARY_FAILED");
    await stop(server);
    const serverExit = await server.done;
    if (serverExit !== 0) throw new Error("SMOKE_SERVER_SHUTDOWN_FAILED");
    result = {
      scope: "isolated-wry-synthetic-transfer-metrics-and-real-server-startup",
      screenLocked,
      health: health.status,
      ready: 200,
      anonymous: anonymous.status,
      serverExit,
      localLogBytes: localLog.length,
      ...report,
    };
  } finally {
    await stop(native);
    await stop(frontend);
    await stop(server);
    for (const [name, process] of [
      ["native", native],
      ["frontend", frontend],
      ["server", server],
    ] as const)
      if (process)
        await writeFile(
          join(area, `${name}.log`),
          `${process.output().stdout}\n${process.output().stderr}`,
          { mode: 0o600 },
        );
    await rm(temporary, { recursive: true, force: true });
  }
  if (result) {
    await writeFile(
      join(area, "result.json"),
      `${JSON.stringify({ ...result, cleanupCompleted: true }, null, 2)}\n`,
      { mode: 0o600 },
    );
    console.log(
      `隔离 Wry 指标与实际服务端启动验收通过（屏幕${screenLocked === false ? "未锁定" : screenLocked === true ? "已锁定，仅内部DOM证据" : "状态未知，仅内部DOM证据"}）；结果在 ${area}`,
    );
  }
}
