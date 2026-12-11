// 独立开发入口只在隐藏的隔离 Wry 窗口运行；正常入口不导入它。
import { i18n } from "@assemble/display";
import { invoke } from "@tauri-apps/api/core";
import { useEffect, useLayoutEffect, useState } from "react";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { useSnapshot } from "@/hooks/use-snapshot";
import { type Bridge, bridge } from "@/lib/bridge";
import { uiText } from "@/lib/i18n";
import { plannerSyncText } from "@/lib/planner-sync";
import type { Snapshot } from "@/lib/types";
import { PlannerCard } from "@/PlannerCard";
import "@/styles/app.css";

type Step =
  | "firstFailure"
  | "firstSuccess"
  | "refreshingRetained"
  | "failedRetained"
  | "retrySuccess"
  | "englishAndLayout"
  | "initialReplyReplay"
  | "oldEventReplay"
  | "newAccountReplyReplay"
  | "newAccountEventReplay"
  | "complete";
let latest: Snapshot | null = null;
let step: Step = "firstFailure";
let checks = 0;
let replyDelivered: (() => void) | null = null;
let eventDelivered: { revision: string; done: () => void } | null = null;

// 包装层只观察真正到达的 IPC/事件，不过滤、改写或合成任何快照。
const source: Bridge = {
  ...bridge,
  snapshot: async () => {
    const value = await bridge.snapshot();
    const done = replyDelivered;
    replyDelivered = null;
    done?.();
    return value;
  },
  subscribe: async (listener) => {
    let active = true;
    const stop = await bridge.subscribe((value) => {
      if (!active) return;
      listener(value);
      if (eventDelivered?.revision === value.snapshotRevision) {
        const { done } = eventDelivered;
        eventDelivered = null;
        done();
      }
    });
    return () => {
      active = false;
      stop();
    };
  },
};

interface RenderControl {
  remount: () => void;
  settle: () => Promise<void>;
}

function isSignedOut(): boolean {
  return latest?.session.phase === "signedOut" && latest.planner === null;
}

function isTransportB(): boolean {
  return (
    latest?.session.phase === "signedIn" &&
    latest.session.account.id === "smoke-transport-b" &&
    latest.planner === null
  );
}

function newerThan(revision: string): boolean {
  return latest !== null && BigInt(latest.snapshotRevision) > BigInt(revision);
}

function atLeast(revision: string | null | undefined): boolean {
  return (
    revision != null &&
    latest !== null &&
    BigInt(latest.snapshotRevision) >= BigInt(revision)
  );
}

async function until(predicate: () => boolean): Promise<void> {
  const deadline = Date.now() + 8000;
  while (!predicate()) {
    if (Date.now() >= deadline) throw new Error("SMOKE_WAIT_FAILED");
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
}

function status(): string {
  return document.querySelector('[role="status"]')?.textContent ?? "";
}

function check(condition: boolean): void {
  if (!condition) throw new Error("SMOKE_ASSERT_FAILED");
  checks += 1;
}

function retry(): void {
  const button = [...document.querySelectorAll("button")].find(
    (item) => item.textContent === plannerSyncText("retry"),
  );
  if (!button || button.disabled) throw new Error("SMOKE_RETRY_UNAVAILABLE");
  button.click();
}

async function mode(value: "healthy" | "failed" | "held") {
  await invoke("planner_smoke_control", { mode: value });
}

async function action(
  value:
    | "armSnapshot"
    | "releaseSnapshot"
    | "replayOldest"
    | "signOut"
    | "adoptB",
) {
  return await invoke<string | null>("planner_smoke_action", { action: value });
}

async function capturedRead(control: RenderControl): Promise<string> {
  await action("armSnapshot");
  control.remount();
  return await invoke<string>("planner_smoke_capture_status");
}

async function releaseRead(control: RenderControl): Promise<void> {
  const delivered = new Promise<void>((resolve) => {
    replyDelivered = resolve;
  });
  await action("releaseSnapshot");
  await delivered;
  await control.settle();
}

async function replayEvent(
  revision: string,
  control: RenderControl,
): Promise<void> {
  const delivered = new Promise<void>((resolve) => {
    eventDelivered = { revision, done: resolve };
  });
  await action("replayOldest");
  await delivered;
  await control.settle();
}

async function orderingChecks(control: RenderControl): Promise<void> {
  step = "initialReplyReplay";
  const oldA = await capturedRead(control);
  const signedOutFence = await action("signOut");
  await until(
    () => isSignedOut() && newerThan(oldA) && atLeast(signedOutFence),
  );
  const signedOutRevision = latest?.snapshotRevision;
  await releaseRead(control);
  check(isSignedOut() && atLeast(signedOutRevision));

  step = "oldEventReplay";
  await replayEvent(oldA, control);
  check(isSignedOut() && atLeast(signedOutRevision));

  step = "newAccountReplyReplay";
  const oldSignedOut = await capturedRead(control);
  const accountBFence = await action("adoptB");
  await until(
    () => isTransportB() && newerThan(oldSignedOut) && atLeast(accountBFence),
  );
  const accountBRevision = latest?.snapshotRevision;
  await releaseRead(control);
  check(isTransportB() && atLeast(accountBRevision));

  step = "newAccountEventReplay";
  await replayEvent(oldA, control);
  check(isTransportB() && atLeast(accountBRevision));
}

async function exercise(control: RenderControl): Promise<void> {
  try {
    await until(
      () =>
        latest?.plannerSync.lastError === "fetchFailed" &&
        !latest.plannerSync.refreshing &&
        status().includes("失败"),
    );
    check(
      latest?.planner === null && latest.plannerSync.lastAppliedAt === null,
    );

    const upcoming = [...document.querySelectorAll("button")].find(
      (button) => button.textContent === uiText("plannerRecent"),
    );
    if (!upcoming) throw new Error("SMOKE_UPCOMING_UNAVAILABLE");
    upcoming.click();

    step = "firstSuccess";
    await mode("healthy");
    retry();
    await until(
      () =>
        latest?.plannerSync.lastAppliedAt !== null &&
        latest?.plannerSync.lastError === null &&
        document.body.textContent?.includes("隔离同步验收") === true,
    );
    check(status().includes("更新于"));
    const firstApplied = latest?.plannerSync.lastAppliedAt;

    step = "refreshingRetained";
    await mode("held");
    retry();
    await until(
      () =>
        latest?.plannerSync.refreshing === true &&
        status().includes("正在同步"),
    );
    check(document.body.textContent?.includes("隔离同步验收") === true);

    step = "failedRetained";
    await mode("failed");
    await until(
      () =>
        latest?.plannerSync.lastError === "fetchFailed" &&
        !latest.plannerSync.refreshing &&
        status().includes("失败"),
    );
    check(
      latest?.plannerSync.lastAppliedAt === firstApplied &&
        document.body.textContent?.includes("隔离同步验收") === true,
    );

    step = "retrySuccess";
    await mode("healthy");
    retry();
    await until(
      () =>
        latest?.plannerSync.lastError === null &&
        latest.plannerSync.lastAppliedAt !== firstApplied &&
        status().includes("更新于"),
    );
    check(latest?.plannerSync.refreshing === false);

    step = "englishAndLayout";
    await i18n.changeLanguage("en");
    await until(() => status().toLowerCase().includes("updated"));
    check(document.documentElement.scrollWidth <= window.innerWidth + 1);

    await orderingChecks(control);
    step = "complete";
    await invoke("planner_smoke_complete", {
      report: { passed: true, step, checks },
    });
  } catch {
    await invoke("planner_smoke_complete", {
      report: { passed: false, step, checks },
    });
  }
}

function Consumer({
  orderingOnly,
  tick,
}: {
  orderingOnly: boolean;
  tick: number;
}) {
  const { snapshot, loadError } = useSnapshot(source);
  const [query, setQuery] = useState("");
  useLayoutEffect(() => {
    latest = snapshot;
  });
  return (
    <main className="mx-auto w-full max-w-3xl p-6">
      {orderingOnly ? (
        <output
          data-render-tick={tick}
          data-snapshot-revision={snapshot?.snapshotRevision ?? "pending"}
        >
          {snapshot?.session.phase ?? "pending"} · {loadError ?? "ok"}
        </output>
      ) : (
        <PlannerCard
          source={source}
          snapshot={snapshot}
          onError={() => undefined}
          query={query}
          onQueryChange={setQuery}
        />
      )}
    </main>
  );
}

function Harness() {
  const [round, setRound] = useState(0);
  const [orderingOnly, setOrderingOnly] = useState(false);
  const [tick, setTick] = useState(0);
  useEffect(() => {
    const control: RenderControl = {
      remount: () =>
        flushSync(() => {
          setOrderingOnly(true);
          setRound((previous) => previous + 1);
        }),
      // IPC 的 Promise 后续微任务先清空，再强制一次 React 提交作为观测屏障；不按耗时猜测。
      settle: () =>
        new Promise((resolve) =>
          setTimeout(() => {
            flushSync(() => setTick((previous) => previous + 1));
            resolve();
          }, 0),
        ),
    };
    void i18n.changeLanguage("zh-CN").then(() => exercise(control));
  }, []);
  return <Consumer key={round} orderingOnly={orderingOnly} tick={tick} />;
}

const root = document.getElementById("root");
if (!root) throw new Error("SMOKE_ROOT_REQUIRED");
createRoot(root).render(<Harness />);
