// 仅开发入口：真实 App/SendPanel，状态全部来自合成 FakeBridge，不发起登录或网络传输。
import { setLanguage } from "@assemble/display";
import { invoke } from "@tauri-apps/api/core";
import { createRoot } from "react-dom/client";
import { App } from "@/App";
import type { TransferView } from "@/lib/types";
import { SendPanel } from "@/SendPanel";
import {
  DEVICE,
  FakeBridge,
  OTHER,
  service,
  snapshot,
  transfer,
} from "@/test-support/fakes";
import "@/styles/app.css";

type Step =
  | "startup"
  | "uploading"
  | "waiting"
  | "verifying"
  | "publishing"
  | "complete"
  | "legacy"
  | "zero"
  | "compact"
  | "finished";
const view =
  new URLSearchParams(location.search).get("view") === "send" ? "send" : "main";
const filename = "synthetic-transfer.bin";
const source = new FakeBridge(current());
source.sentAs = ["smoke-transfer"];
let checks = 0;
let step: Step = "startup";

function current(item?: TransferView) {
  return snapshot({
    phase: "signedIn",
    service: service({ target: "development", reachable: true }),
    devices: [DEVICE, { ...OTHER, name: "Smoke recipient", online: true }],
    transfers: item ? [item] : [],
    planner: null,
    draft: { id: "smoke-draft", files: [{ name: filename, size: 524_288 }] },
  });
}

function item(
  stage: NonNullable<TransferView["metrics"]>["stage"],
  phase: TransferView["phase"] = "inProgress",
) {
  return transfer({
    id: "smoke-transfer",
    name: filename,
    direction: "out",
    target: "device",
    size: 524_288,
    phase,
    progress: phase === "complete" ? 1 : 0.5,
    metrics: {
      stage,
      transferredBytes: 262_144,
      elapsedMs: 1000,
      bytesPerSecond: 262_144,
    },
  });
}

async function until(ready: () => boolean) {
  const deadline = Date.now() + 5000;
  while (Date.now() < deadline) {
    if (ready()) return;
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  throw new Error("SMOKE_DOM_TIMEOUT");
}

function row(): HTMLElement | null {
  return view === "main"
    ? document.getElementById("transfer-smoke-transfer")
    : (document
        .querySelector<HTMLElement>(`[title="${filename}"]`)
        ?.closest("li") ?? null);
}

function summary() {
  return row()?.querySelector("p.tabular-nums")?.textContent ?? "";
}

function check(value: boolean) {
  if (!value) throw new Error("SMOKE_ASSERT_FAILED");
  checks += 1;
}

function fits() {
  const element = row();
  return (
    document.documentElement.scrollWidth <= innerWidth + 1 &&
    element !== null &&
    element.scrollWidth <= element.clientWidth + 1
  );
}

async function push(value: TransferView, expected: string) {
  source.push(current(value));
  await until(() => summary().startsWith(expected));
}

async function exercise() {
  await document.fonts.ready;
  if (view === "send") {
    await until(
      () => document.querySelector('[title="Smoke recipient"]') !== null,
    );
    document
      .querySelector<HTMLElement>('[title="Smoke recipient"]')
      ?.closest("button")
      ?.click();
  }
  for (const language of ["zh-CN", "en"] as const) {
    setLanguage(language);
    const chinese = language === "zh-CN";
    const speed = chinese ? "256 KB/秒" : "256 KB/s";
    const speedSuffix = chinese ? "/秒" : "/s";
    step = "uploading";
    await push(item("uploading"), chinese ? "正在上传" : "Uploading");
    check(
      summary().includes(
        chinese ? "已传 256 KB · 用时 1 秒" : "256 KB transferred · Elapsed 1s",
      ),
    );
    check(summary().includes(speed));
    check(fits());
    for (const [stage, label] of [
      ["waiting", chinese ? "等待对方接收" : "Waiting for the other device"],
      ["verifying", chinese ? "核验完整性" : "Verifying integrity"],
      ["publishing", chinese ? "保存文件" : "Saving file"],
      ["complete", chinese ? "已完成" : "Complete"],
    ] as const) {
      step = stage;
      await push(
        item(
          stage,
          stage === "waiting"
            ? "waiting"
            : stage === "complete"
              ? "complete"
              : "inProgress",
        ),
        label,
      );
      check(summary().startsWith(label));
      // 故意保留夹具的旧速率，确认当前非传字节阶段不会显示它。
      check(!summary().includes(speedSuffix));
    }
    step = "legacy";
    source.push(
      current(
        transfer({ ...item("complete", "complete"), metrics: undefined }),
      ),
    );
    await until(() => row() !== null && summary() === "");
    check(summary() === "");
    step = "zero";
    const zero = item("uploading");
    zero.metrics = {
      stage: "uploading",
      transferredBytes: 0,
      elapsedMs: 0,
      bytesPerSecond: null,
    };
    await push(zero, chinese ? "正在上传" : "Uploading");
    check(
      summary().includes(
        chinese ? "已传 0 B · 用时 0 秒" : "0 B transferred · Elapsed 0s",
      ) && !summary().includes(speedSuffix),
    );
  }
  step = "compact";
  await invoke("transfer_smoke_compact");
  const width = view === "main" ? 720 : 380;
  await until(() => innerWidth <= width + 1);
  await new Promise<void>((resolve) =>
    requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
  );
  check(innerWidth <= width + 1);
  check(fits());
  step = "finished";
}

const root = document.getElementById("root");
if (!root) throw new Error("SMOKE_ROOT_MISSING");
setLanguage("zh-CN");
createRoot(root).render(
  view === "main" ? <App bridge={source} /> : <SendPanel bridge={source} />,
);
void exercise().then(
  () =>
    invoke("transfer_smoke_report", {
      report: { view, passed: true, checks, step },
    }),
  () =>
    invoke("transfer_smoke_report", {
      report: { view, passed: false, checks, step },
    }),
);
