import { expect, test } from "bun:test";
import { join, resolve } from "node:path";
import {
  isolatedEnvironment,
  PlannerFaultController,
  selectSimulatorSpec,
  serverExecutable,
} from "./simulator-support";

test("模拟器选择只返回新建所需型号和最新可用 iOS 系统", () => {
  const result = selectSimulatorSpec(
    "iPhone 17 Pro",
    [{ name: "iPhone 17 Pro", identifier: "type-17" }],
    [
      {
        identifier: "com.apple.CoreSimulator.SimRuntime.iOS-26-6",
        version: "26.6",
        isAvailable: true,
      },
      {
        identifier: "com.apple.CoreSimulator.SimRuntime.iOS-26-10",
        version: "26.10",
        isAvailable: true,
      },
      {
        identifier: "com.apple.CoreSimulator.SimRuntime.iOS-27-0",
        version: "27.0",
        isAvailable: false,
      },
      {
        identifier: "com.apple.CoreSimulator.SimRuntime.watchOS-99-0",
        version: "99.0",
        isAvailable: true,
      },
    ],
  );
  expect(result).toEqual({
    deviceType: "type-17",
    runtime: "com.apple.CoreSimulator.SimRuntime.iOS-26-10",
  });
  expect(() => selectSimulatorSpec("missing", [], [])).toThrow();
});

test("隔离环境移除真实服务与测试注入变量，保留工具链和独立 target", () => {
  expect(
    isolatedEnvironment({
      PATH: "/tools",
      HOME: "/home/test",
      CARGO_TARGET_DIR: "/isolated/target",
      ASSEMBLE_SMTP_PASSWORD: "synthetic-secret",
      ASSEMBLE_SERVER_ORIGIN: "https://invalid.test",
      TEST_RUNNER_ASSEMBLE_PASSWORD: "synthetic-password",
      SIMCTL_CHILD_ASSEMBLE_SERVER_ORIGIN: "https://invalid.test",
      EMPTY: undefined,
    }),
  ).toEqual({
    PATH: "/tools",
    HOME: "/home/test",
    CARGO_TARGET_DIR: "/isolated/target",
  });
  const project = resolve("project");
  const independentTarget = resolve("unique", "target");
  expect(serverExecutable(project, undefined)).toBe(
    join(project, "target", "debug", "assemble-server"),
  );
  expect(serverExecutable(project, join("target", "r21"))).toBe(
    join(project, "target", "r21", "debug", "assemble-server"),
  );
  expect(serverExecutable(project, independentTarget)).toBe(
    join(independentTarget, "debug", "assemble-server"),
  );
});

test("planner 故障门可观测地持有请求，释放失败后不触及后端，恢复走真实转发", async () => {
  const faults = new PlannerFaultController();
  let forwarded = 0;
  const forward = async () => {
    forwarded += 1;
    return new Response("actual backend");
  };
  faults.setMode("hold");
  const first = faults.planner(forward);
  const second = faults.planner(forward);
  expect(faults.status()).toEqual({
    mode: "hold",
    held: 2,
    plannerRequests: 2,
  });
  expect(forwarded).toBe(0);
  faults.setMode("fail");
  expect((await first).status).toBe(503);
  expect((await second).status).toBe(503);
  expect(faults.status().held).toBe(0);
  expect(forwarded).toBe(0);
  faults.setMode("pass");
  expect(await (await faults.planner(forward)).text()).toBe("actual backend");
  expect(forwarded).toBe(1);
});

test("释放成功仍由后端响应，控制接口拒绝任意模式与方法", async () => {
  const faults = new PlannerFaultController();
  faults.setMode("hold");
  const result = faults.planner(async () => new Response("read after release"));
  const request = (body: string) =>
    new Request("http://127.0.0.1/control", { method: "POST", body });
  expect((await faults.control(request('{"mode":"invalid"}'))).status).toBe(
    400,
  );
  expect(faults.status().held).toBe(1);
  expect(
    (
      await faults.control(
        new Request("http://127.0.0.1/control", { method: "DELETE" }),
      )
    ).status,
  ).toBe(405);
  expect((await faults.control(request('{"mode":"pass"}'))).status).toBe(200);
  expect(await (await result).text()).toBe("read after release");
});
