import { resolve } from "node:path";

export interface SimulatorDeviceType {
  name: string;
  identifier: string;
}

export interface SimulatorRuntime {
  identifier: string;
  version: string;
  isAvailable: boolean;
}

/** 只选创建新设备所需的型号与系统，不选择或修改现有设备。 */
export function selectSimulatorSpec(
  name: string,
  types: SimulatorDeviceType[],
  runtimes: SimulatorRuntime[],
) {
  const type = types.find(
    (candidate) => candidate.name === name || candidate.identifier === name,
  );
  const runtime = runtimes
    .filter(
      (candidate) =>
        candidate.isAvailable &&
        candidate.identifier.startsWith(
          "com.apple.CoreSimulator.SimRuntime.iOS-",
        ),
    )
    .sort((left, right) => {
      const a = left.version.split(".").map(Number);
      const b = right.version.split(".").map(Number);
      for (let index = 0; index < Math.max(a.length, b.length); index += 1) {
        if ((a[index] ?? 0) !== (b[index] ?? 0))
          return (b[index] ?? 0) - (a[index] ?? 0);
      }
      return left.identifier.localeCompare(right.identifier);
    })[0];
  if (!type || !runtime)
    throw new Error("no matching device type and available iOS runtime");
  return { deviceType: type.identifier, runtime: runtime.identifier };
}

/** 测试服务不继承真实站点的地址、凭据或模拟器注入配置。 */
export function isolatedEnvironment(
  environment: NodeJS.ProcessEnv,
): Record<string, string> {
  return Object.fromEntries(
    Object.entries(environment).filter(
      (entry): entry is [string, string] =>
        entry[1] !== undefined &&
        !entry[0].startsWith("ASSEMBLE_") &&
        !entry[0].startsWith("TEST_RUNNER_ASSEMBLE_") &&
        !entry[0].startsWith("SIMCTL_CHILD_ASSEMBLE_"),
    ),
  );
}

export function serverExecutable(root: string, target: string | undefined) {
  return resolve(root, target ?? "target", "debug/assemble-server");
}

type PlannerMode = "pass" | "hold" | "fail";

/** 只控制本次回环代理的 planner HTTP，不在应用或正式服务里添加测试入口。 */
export class PlannerFaultController {
  private mode: PlannerMode = "pass";
  private requests = 0;
  private readonly waiting = new Set<(mode: PlannerMode) => void>();

  status() {
    return {
      mode: this.mode,
      held: this.waiting.size,
      plannerRequests: this.requests,
    };
  }

  setMode(mode: PlannerMode) {
    this.mode = mode;
    if (mode !== "hold") {
      for (const resume of this.waiting) resume(mode);
      this.waiting.clear();
    }
  }

  async control(request: Request): Promise<Response> {
    if (request.method === "GET") return Response.json(this.status());
    if (request.method !== "POST") return new Response(null, { status: 405 });
    let value: unknown;
    try {
      value = await request.json();
    } catch {
      return new Response(null, { status: 400 });
    }
    const mode =
      value !== null && typeof value === "object" && "mode" in value
        ? value.mode
        : null;
    if (mode !== "pass" && mode !== "hold" && mode !== "fail")
      return new Response(null, { status: 400 });
    this.setMode(mode);
    return Response.json(this.status());
  }

  async planner(forward: () => Promise<Response>): Promise<Response> {
    this.requests += 1;
    let mode = this.mode;
    if (mode === "hold") {
      mode = await new Promise<PlannerMode>((resolve) => {
        this.waiting.add(resolve);
      });
    }
    if (mode === "fail") {
      return Response.json(
        { error: { code: "INTERNAL", message: "isolated planner failure" } },
        { status: 503 },
      );
    }
    return forward();
  }
}
