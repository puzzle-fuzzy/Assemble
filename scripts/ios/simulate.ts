// 本次独占的模拟器、临时回环服务与真实界面验收。不开 Simulator 窗口，不碰现有设备、
// Mac 钥匙串或已安装的桌面端；结束后只删除本次创建的模拟器与中间构建产物。
// ASSEMBLE_IOS_SIMULATOR 现在选择新设备的型号（默认 iPhone 17 Pro），不再复用同名设备。
import { Database } from "bun:sqlite";
import { type ChildProcess, spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import {
  closeSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import {
  isolatedEnvironment,
  PlannerFaultController,
  type SimulatorDeviceType,
  type SimulatorRuntime,
  selectSimulatorSpec,
  serverExecutable,
} from "./simulator-support";

if (process.platform !== "darwin")
  throw new Error("ios:simulate requires macOS");
// 旧开关会误导人以为沿用已有设备；必须在创建目录、设备或启动进程之前解释新基线。
if (process.env.ASSEMBLE_IOS_KEEP_APP === "1")
  throw new Error(
    "ios:simulate now creates and deletes its own simulator; ASSEMBLE_IOS_KEEP_APP=1 is no longer supported. The UI flow verifies permission/session persistence by relaunching on that owned simulator.",
  );

const root = fileURLToPath(new URL("../..", import.meta.url));
const ios = join(root, "apps/ios");
const environment = isolatedEnvironment(process.env);
const server = serverExecutable(root, environment.CARGO_TARGET_DIR);
const simulator = process.env.ASSEMBLE_IOS_SIMULATOR ?? "iPhone 17 Pro";
const only = process.env.ASSEMBLE_IOS_ONLY;
const stamp = `${new Date().toISOString().replace(/[:.]/g, "-")}-${randomBytes(4).toString("hex")}`;
const report = join(root, ".artifacts/ios", stamp);
const derivedData = join(report, "DerivedData");
const account = "iostest";
const email = "iostest@example.test";
const password = randomBytes(18).toString("hex");

function run(
  command: string,
  args: string[],
  options: { cwd?: string; env?: Record<string, string> } = {},
) {
  const result = spawnSync(command, args, {
    cwd: options.cwd ?? root,
    env: { ...environment, ...options.env },
    stdio: "inherit",
  });
  if (result.status !== 0)
    throw new Error(`${command} ${args[0]} exited with ${result.status}`);
}

function capture(command: string, args: string[]) {
  const result = spawnSync(command, args, {
    cwd: root,
    env: environment,
    encoding: "utf8",
  });
  if (result.status !== 0)
    throw new Error(`${command} ${args[0]} exited with ${result.status}`);
  return result.stdout;
}

const descriptors = new Set<number>();
function openLog(name: string) {
  const descriptor = openSync(join(report, name), "w", 0o600);
  descriptors.add(descriptor);
  return descriptor;
}
function closeLog(descriptor: number) {
  if (descriptors.delete(descriptor)) closeSync(descriptor);
}

function runLogged(command: string, args: string[], name: string, cwd = root) {
  const output = openLog(name);
  const result = spawnSync(command, args, {
    cwd,
    env: environment,
    stdio: ["ignore", output, output],
  });
  closeLog(output);
  if (result.status !== 0)
    throw new Error(
      `${command} ${args[0]} exited with ${result.status}; see ${join(report, name)}`,
    );
}

function freePort() {
  const socket = Bun.listen({
    hostname: "127.0.0.1",
    port: 0,
    socket: { data() {}, error() {} },
  });
  const port = socket.port;
  socket.stop(true);
  return port;
}

async function stopChild(child: ChildProcess | undefined) {
  if (!child?.pid || child.exitCode !== null || child.signalCode !== null)
    return;
  await new Promise<void>((resolve) => {
    const timeout = setTimeout(() => child.kill("SIGKILL"), 10_000);
    const finish = () => {
      clearTimeout(timeout);
      resolve();
    };
    child.once("close", finish);
    child.once("error", finish);
    child.kill("SIGTERM");
  });
}

let deviceID: string | undefined;
let data: string | undefined;
let configured: string | undefined;
let serverProcess: ChildProcess | undefined;
let streaming: ChildProcess | undefined;
let testing: ChildProcess | undefined;
let proxy: ReturnType<typeof Bun.serve> | undefined;
const faults = new PlannerFaultController();
const cleanupFailures: string[] = [];
mkdirSync(report, { recursive: true, mode: 0o700 });

try {
  const types = JSON.parse(
    capture("xcrun", ["simctl", "list", "devicetypes", "-j"]),
  ) as { devicetypes: SimulatorDeviceType[] };
  const runtimes = JSON.parse(
    capture("xcrun", ["simctl", "list", "runtimes", "-j"]),
  ) as { runtimes: SimulatorRuntime[] };
  const spec = selectSimulatorSpec(
    simulator,
    types.devicetypes,
    runtimes.runtimes,
  );
  const createdID = capture("xcrun", [
    "simctl",
    "create",
    `Assemble acceptance ${stamp}`,
    spec.deviceType,
    spec.runtime,
  ]).trim();
  if (!/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(createdID))
    throw new Error("simctl create did not return a device UUID");
  deviceID = createdID;
  run("xcrun", ["simctl", "boot", deviceID]);
  run("xcrun", ["simctl", "bootstatus", deviceID, "-b"]);

  data = mkdtempSync(join(tmpdir(), "assemble-ios-"));
  const backendPort = freePort();
  const backend = `http://127.0.0.1:${backendPort}`;
  const controlPath = `/__assemble_ios_driver/${randomBytes(24).toString("hex")}`;
  proxy = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    idleTimeout: 0,
    async fetch(request) {
      const url = new URL(request.url);
      if (url.pathname === controlPath) return faults.control(request);
      const forward = async () => {
        try {
          return await fetch(
            new Request(`${backend}${url.pathname}${url.search}`, request),
            { redirect: "manual" },
          );
        } catch {
          return Response.json(
            {
              error: {
                code: "INTERNAL",
                message: "isolated backend unavailable",
              },
            },
            { status: 503 },
          );
        }
      };
      return url.pathname === "/v1/planner" && request.method === "GET"
        ? faults.planner(forward)
        : forward();
    },
  });
  const origin = `http://127.0.0.1:${proxy.port}`;
  const serverEnvironment = {
    ...environment,
    ASSEMBLE_DATA_DIR: data,
    ASSEMBLE_PUBLIC_ORIGIN: origin,
    ASSEMBLE_ADDR: `127.0.0.1:${backendPort}`,
  };
  writeFileSync(
    join(report, "scope.json"),
    JSON.stringify(
      {
        simulator: deviceID,
        origin,
        backend,
        deviceType: spec.deviceType,
        runtime: spec.runtime,
        isolated: true,
        tests: only ?? "all",
      },
      null,
      2,
    ),
    { mode: 0o600 },
  );

  run("cargo", ["build", "-p", "assemble-server"]);
  run("xcodegen", ["generate"], {
    cwd: ios,
    env: { ASSEMBLE_SERVER_ORIGIN: origin },
  });
  const destination = `platform=iOS Simulator,id=${deviceID}`;
  runLogged(
    "xcodebuild",
    [
      "build-for-testing",
      "-project",
      "Assemble.xcodeproj",
      "-scheme",
      "Assemble",
      "-derivedDataPath",
      derivedData,
      "-destination",
      destination,
      // 模拟器钥匙串也检查签名 entitlement；使用 ad-hoc，不选择证书或开发团队。
      "CODE_SIGNING_ALLOWED=YES",
      "CODE_SIGN_IDENTITY=-",
      "DEVELOPMENT_TEAM=",
    ],
    "build.log",
    ios,
  );
  const signing = spawnSync(
    "/usr/bin/codesign",
    [
      "--display",
      "--verbose=4",
      "--entitlements",
      "-",
      join(derivedData, "Build/Products/Debug-iphonesimulator/Assemble.app"),
    ],
    { env: environment, encoding: "utf8" },
  );
  writeFileSync(
    join(report, "signing.log"),
    `${signing.stdout ?? ""}${signing.stderr ?? ""}`,
    { mode: 0o600 },
  );
  if (signing.status !== 0 || !/^Signature=adhoc$/m.test(signing.stderr ?? ""))
    throw new Error(
      "the owned simulator app must have an ad-hoc signature; see signing.log",
    );

  // 账户和验证标记仅存在于本次新建的库里；不发邮件，也不继承站点密钥。
  const created = spawnSync(server, ["create-account", account], {
    cwd: root,
    env: serverEnvironment,
    input: `${password}\n`,
    encoding: "utf8",
  });
  if (created.status !== 0)
    throw new Error(`isolated create-account exited with ${created.status}`);
  const database = new Database(join(data, "assemble.sqlite3"));
  try {
    database
      .query(
        "UPDATE accounts SET email = ?, email_verified_at = 1 WHERE username = ?",
      )
      .run(email, account);
  } finally {
    database.close();
  }
  const serverLog = openLog("server.log");
  serverProcess = spawn(server, ["serve"], {
    cwd: root,
    env: serverEnvironment,
    stdio: ["ignore", serverLog, serverLog],
  });
  let serverFailed = false;
  serverProcess.once("error", () => {
    serverFailed = true;
  });
  let healthy = false;
  for (let attempt = 0; attempt < 60 && !healthy; attempt += 1) {
    if (serverFailed || serverProcess.exitCode !== null) break;
    try {
      healthy = (await fetch(`${origin}/healthz`)).ok;
    } catch {
      /* 仍在启动。 */
    }
    if (!healthy) await Bun.sleep(500);
  }
  if (!healthy)
    throw new Error(
      "the isolated local server did not answer its health check",
    );

  const products = join(derivedData, "Build/Products");
  const generated = readdirSync(products).find((name) =>
    name.endsWith(".xctestrun"),
  );
  if (!generated)
    throw new Error("build-for-testing produced no .xctestrun file");
  const configuration = JSON.parse(
    capture("plutil", [
      "-convert",
      "json",
      "-o",
      "-",
      join(products, generated),
    ]),
  ) as Record<string, unknown>;
  const ui = configuration.AssembleUITests;
  if (!ui || typeof ui !== "object")
    throw new Error("the generated test configuration has no UI test target");
  const uiSettings = ui as Record<string, unknown>;
  uiSettings.EnvironmentVariables = {
    ...(uiSettings.EnvironmentVariables as Record<string, string> | undefined),
    ASSEMBLE_ORIGIN: origin,
    ASSEMBLE_EMAIL: email,
    ASSEMBLE_PASSWORD: password,
    ASSEMBLE_TEST_CONTROL: `${origin}${controlPath}`,
  };
  // 密码不进命令行；只在权限 0600 的本次配置里，finally 删除。
  configured = join(products, "assemble-isolated-configured.xctestrun");
  writeFileSync(configured, JSON.stringify(configuration), {
    mode: 0o600,
    flag: "wx",
  });
  run("plutil", ["-convert", "binary1", configured]);

  const appLog = openLog("app.log");
  streaming = spawn(
    "xcrun",
    [
      "simctl",
      "spawn",
      deviceID,
      "log",
      "stream",
      "--style",
      "compact",
      "--level",
      "info",
      "--predicate",
      'subsystem == "com.puzzlefuzzy.assemble.ios"',
    ],
    { env: environment, stdio: ["ignore", appLog, "ignore"] },
  );
  streaming.once("error", () => {});
  const testLog = openLog("xcodebuild.log");
  // 必须异步等测试进程：同步 spawn 会挡住本进程里的 HTTP 故障代理。
  testing = spawn(
    "xcodebuild",
    [
      "test-without-building",
      "-xctestrun",
      configured,
      "-destination",
      destination,
      "-resultBundlePath",
      join(report, "result.xcresult"),
      "-parallel-testing-enabled",
      "NO",
      ...(only ? ["-only-testing", only] : []),
    ],
    { cwd: ios, env: environment, stdio: ["ignore", testLog, testLog] },
  );
  const status = await new Promise<number>((resolve, reject) => {
    testing?.once("error", () =>
      reject(new Error("xcodebuild test could not start")),
    );
    testing?.once("close", (code) => resolve(code ?? -1));
  });
  closeLog(testLog);
  await stopChild(streaming);
  closeLog(appLog);
  spawnSync(
    "xcrun",
    [
      "xcresulttool",
      "export",
      "attachments",
      "--path",
      join(report, "result.xcresult"),
      "--output-path",
      join(report, "screenshots"),
    ],
    { env: environment, stdio: "ignore" },
  );
  if (status !== 0)
    throw new Error(`xcodebuild test exited with ${status}; see ${report}`);
} finally {
  const clean = (label: string, action: () => void) => {
    try {
      action();
    } catch {
      cleanupFailures.push(label);
    }
  };
  const cleanAsync = async (label: string, action: () => Promise<unknown>) => {
    try {
      await action();
    } catch {
      cleanupFailures.push(label);
    }
  };
  await cleanAsync("test process stop", () => stopChild(testing));
  await cleanAsync("log process stop", () => stopChild(streaming));
  faults.setMode("fail");
  await cleanAsync("proxy stop", async () => proxy?.stop(true));
  await cleanAsync("server stop", () => stopChild(serverProcess));
  for (const descriptor of descriptors)
    clean("log close", () => closeLog(descriptor));
  for (const name of [
    "build.log",
    "signing.log",
    "server.log",
    "app.log",
    "xcodebuild.log",
  ]) {
    const path = join(report, name);
    clean("log scrub", () => {
      try {
        writeFileSync(
          path,
          readFileSync(path, "utf8").replaceAll(password, "<test password>"),
          { mode: 0o600 },
        );
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
      }
    });
  }
  if (configured) {
    const path = configured;
    clean("test configuration removal", () => rmSync(path, { force: true }));
  }
  if (data) {
    const path = data;
    clean("temporary data removal", () =>
      rmSync(path, { recursive: true, force: true }),
    );
  }
  clean("owned intermediate products removal", () =>
    rmSync(derivedData, { recursive: true, force: true }),
  );
  if (deviceID) {
    // 关机失败可能只是它已经关了；删除必须成功。绝不操作 all、booted 或现有设备列表。
    spawnSync("xcrun", ["simctl", "shutdown", deviceID], {
      env: environment,
      stdio: "ignore",
    });
    const deleted = spawnSync("xcrun", ["simctl", "delete", deviceID], {
      env: environment,
      stdio: "ignore",
    });
    if (deleted.status !== 0) cleanupFailures.push("owned simulator removal");
  }
  if (cleanupFailures.length) {
    process.exitCode = 1;
    console.error(
      `isolated cleanup failed: ${cleanupFailures.join(", ")}; see ${report}`,
    );
  }
}
if (!cleanupFailures.length)
  console.log(
    only
      ? `独立模拟器只运行了 ${only}。截图和日志在 ${report}`
      : `独立模拟器里走通了配对、同步状态、系统排程和通知点开。截图和日志在 ${report}`,
  );
