// 用受控的命令回执与状态推送观察名单刷新；前端不能凭 Promise 成功制造新鲜度。
import { afterEach, beforeEach, expect, setSystemTime, test } from "bun:test";
import { setLanguage } from "@assemble/display";
import { act, useEffect, useState } from "react";
import { BridgeError } from "@/lib/bridge";
import type { PlannerView, Snapshot } from "@/lib/types";
import en from "@/locales/planner-sync.en.json";
import zhCN from "@/locales/planner-sync.zh-CN.json";
import { PlannerCard } from "@/PlannerCard";
import {
  button,
  cleanup,
  click,
  field,
  fill,
  render,
  text,
  typeInto,
} from "@/test-support/dom";
import { ACCOUNT, FakeBridge, PLANNER, snapshot } from "@/test-support/fakes";

const EMPTY: PlannerView = {
  revision: "0",
  schedules: [],
  reminders: [],
  notifications: [],
  focus: null,
  compose: null,
};
const NEVER = { lastAppliedAt: null, refreshing: false, lastError: null };
const APPLIED = new Date(2026, 10, 24, 14, 30, 9).toISOString();

beforeEach(async () => {
  document.body.replaceChildren();
  setSystemTime(new Date(2026, 10, 25, 12));
  await act(async () => setLanguage("zh-CN"));
});

afterEach(async () => {
  await cleanup();
  setSystemTime();
  await act(async () => setLanguage("zh-CN"));
});

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((done, fail) => {
    resolve = done;
    reject = fail;
  });
  return { promise, resolve, reject };
}

function PlannerHarness({
  initial,
  source,
  errors,
  register,
}: {
  initial: Snapshot;
  source: FakeBridge;
  errors: string[];
  register: (apply: (next: Snapshot) => void) => void;
}) {
  const [current, setCurrent] = useState(initial);
  const [query, setQuery] = useState("");
  useEffect(() => register(setCurrent), [register]);
  return (
    <PlannerCard
      key={
        current.session.phase === "signedIn"
          ? current.session.account.id
          : "signedOut"
      }
      source={source}
      snapshot={current}
      query={query}
      onQueryChange={setQuery}
      onError={(error) => {
        if (error !== null) errors.push(error);
      }}
    />
  );
}

async function mounted(initial: Snapshot) {
  const source = new FakeBridge(initial);
  const requests: ReturnType<typeof deferred<Snapshot>>[] = [];
  const errors: string[] = [];
  source.plannerRefresh = () => {
    source.calls.push("plannerRefresh");
    const request = deferred<Snapshot>();
    requests.push(request);
    return request.promise;
  };
  let apply!: (next: Snapshot) => void;
  const view = await render(
    <PlannerHarness
      initial={initial}
      source={source}
      errors={errors}
      register={(update) => {
        apply = update;
      }}
    />,
  );
  await click(button(view.host, "近期"));
  return {
    ...view,
    source,
    requests,
    errors,
    async push(next: Snapshot) {
      source.current = next;
      await act(async () => apply(next));
    },
  };
}

test("首次失败与真正空名单分开，重试期间只发一次请求并采用 Rust 的成功时间", async () => {
  const initial = snapshot({
    phase: "signedIn",
    planner: null,
    plannerSync: NEVER,
  });
  const view = await mounted(initial);
  expect(view.requests).toHaveLength(1);
  expect(text(view.host)).toContain("正在同步");
  expect(text(view.host)).not.toContain("暂无即将到来的安排");
  expect(button(view.host, "重新同步")?.disabled).toBe(true);
  const failed = {
    ...initial,
    plannerSync: { ...NEVER, lastError: "fetchFailed" as const },
  };
  await view.push(failed);
  await act(async () =>
    view.requests[0]?.reject(new BridgeError("UNREACHABLE", "fetch failed")),
  );
  expect(text(view.host)).toContain("同步失败，尚未获取名单。");
  expect(text(view.host)).not.toContain("暂无即将到来的安排");
  expect(view.errors).toEqual([]);
  await click(button(view.host, "重新同步"));
  await click(button(view.host, "重新同步"));
  expect(view.requests).toHaveLength(2);
  expect(button(view.host, "重新同步")?.disabled).toBe(true);
  // 命令返回本身不能冒充已经应用名单，时间仍等状态快照。
  await act(async () => view.requests[1]?.resolve(failed));
  expect(text(view.host)).toContain("同步失败，尚未获取名单。");
  const applied = {
    ...initial,
    planner: EMPTY,
    plannerSync: { ...NEVER, lastAppliedAt: APPLIED },
  };
  await view.push(applied);
  expect(text(view.host)).toContain("更新于");
  expect(text(view.host)).toContain("暂无即将到来的安排。");
  expect(button(view.host, "重新同步")?.disabled).toBe(false);
  expect(view.errors).toEqual([]);
});

test("空的本机草稿状态尚未同步，connected 不代表已获取空名单", async () => {
  const view = await mounted(
    snapshot({
      phase: "signedIn",
      service: { target: "production", reachable: true, stream: "connected" },
      planner: EMPTY,
      plannerSync: NEVER,
    }),
  );
  expect(text(view.host)).toContain("尚未同步");
  expect(text(view.host)).not.toContain("暂无即将到来的安排");
  expect(text(view.host)).not.toContain("更新于");
});

test("刷新失败保留跨日名单、搜索与编辑草稿，两种语言均给出日期", async () => {
  const loaded = snapshot({
    phase: "signedIn",
    planner: PLANNER,
    plannerSync: { ...NEVER, lastAppliedAt: APPLIED },
  });
  const view = await mounted(loaded);
  await typeInto(view.host, "火车");
  await click(button(view.host, "新建提醒"));
  await fill(view.host, "标题", "未保存的草稿");
  await click(button(view.host, "重新同步"));
  await view.push({
    ...loaded,
    plannerSync: { ...loaded.plannerSync, refreshing: true },
  });
  expect(field(view.host, "标题").value).toBe("未保存的草稿");
  await view.push({
    ...loaded,
    plannerSync: { ...loaded.plannerSync, lastError: "fetchFailed" },
  });
  await act(async () =>
    view.requests[0]?.reject(new BridgeError("UNREACHABLE", "fetch failed")),
  );
  const zhTime = new Intl.DateTimeFormat("zh-CN", {
    dateStyle: "short",
    timeStyle: "medium",
    hour12: false,
  }).format(new Date(APPLIED));
  expect(text(view.host)).toContain(`同步失败，保留 ${zhTime} 的名单。`);
  expect(zhTime).toContain("24");
  expect(field(view.host, "标题").value).toBe("未保存的草稿");
  await click(button(view.host, "取消"));
  expect(
    view.host.querySelector<HTMLInputElement>(
      'input[aria-label="搜索日程与提醒"]',
    )?.value,
  ).toBe("火车");
  expect(text(view.host)).toContain("火车");
  expect(text(view.host)).not.toContain("给妈妈打电话");
  await act(async () => setLanguage("en"));
  const enTime = new Intl.DateTimeFormat("en", {
    dateStyle: "short",
    timeStyle: "medium",
    hour12: false,
  }).format(new Date(APPLIED));
  expect(text(view.host)).toContain(
    `Sync failed. Showing the list from ${enTime}.`,
  );
  expect(button(view.host, "Sync again")).toBeDefined();
  expect(view.errors).toEqual([]);
});

test("写入成功但后续刷新失败仍收起表单，只显示名单刷新失败", async () => {
  const loaded = snapshot({
    phase: "signedIn",
    planner: PLANNER,
    plannerSync: { ...NEVER, lastAppliedAt: APPLIED },
  });
  const view = await mounted(loaded);
  const writing = deferred<Snapshot>();
  view.source.reminderCreate = () => writing.promise;
  await click(button(view.host, "新建提醒"));
  await fill(view.host, "标题", "已经保存");
  await fill(view.host, "到点时间", "2026-11-26T09:07");
  await click(button(view.host, "保存"));
  const failed = {
    ...loaded,
    plannerSync: { ...loaded.plannerSync, lastError: "fetchFailed" as const },
  };
  await view.push(failed);
  await act(async () => writing.resolve(failed));
  expect(button(view.host, "保存")).toBeUndefined();
  expect(text(view.host)).toContain("同步失败，保留");
  expect(view.errors).toEqual([]);
});

test("按账户重挂卡片后旧刷新回调不禁用新会话，也不向新会话报告错误", async () => {
  const initial = snapshot({
    phase: "signedIn",
    planner: null,
    plannerSync: NEVER,
  });
  const view = await mounted(initial);
  const next = snapshot({
    phase: "signedIn",
    planner: null,
    plannerSync: NEVER,
  });
  if (next.session.phase !== "signedIn") throw new Error("missing session");
  // 即使设备标识相同，账户变了也属于新的请求现场。
  next.session = {
    ...next.session,
    account: { ...ACCOUNT, id: "another-account" },
  };
  await view.push(next);
  expect(view.requests).toHaveLength(2);
  await act(async () =>
    view.requests[0]?.reject(
      new BridgeError("INVALID_STATE", "late invalid state"),
    ),
  );
  expect(button(view.host, "重新同步")?.disabled).toBe(true);
  expect(text(view.host)).toContain("正在同步");
  expect(view.errors).toEqual([]);
  await act(async () => view.requests[1]?.resolve(next));
  expect(button(view.host, "重新同步")?.disabled).toBe(false);
  expect(text(view.host)).toContain("尚未同步");
});

test("当前会话的 IPC 与授权错误仍明确提示，不冒充已记录的抓取失败", async () => {
  const view = await mounted(snapshot({ phase: "signedIn" }));
  for (const code of ["INVALID_STATE", "INVALID_RESPONSE", "UNAUTHORIZED"]) {
    await click(button(view.host, "重新同步"));
    await act(async () =>
      view.requests.at(-1)?.reject(new BridgeError(code, "safe test failure")),
    );
    expect(button(view.host, "重新同步")?.disabled).toBe(false);
  }
  expect(view.errors).toEqual([
    "INVALID_STATE",
    "INVALID_RESPONSE",
    "UNAUTHORIZED",
  ]);
  expect(text(view.host)).not.toContain("同步失败，保留");
});

test("无效响应只有观察到本次 Rust 抓取失败才不重复告警，旧失败不能掩盖新 IPC 错误", async () => {
  const loaded = snapshot({
    phase: "signedIn",
    plannerSync: { ...NEVER, lastAppliedAt: APPLIED },
  });
  const view = await mounted(loaded);
  await click(button(view.host, "重新同步"));
  await view.push({
    ...loaded,
    plannerSync: { ...loaded.plannerSync, refreshing: true },
  });
  const failed = {
    ...loaded,
    plannerSync: { ...loaded.plannerSync, lastError: "fetchFailed" as const },
  };
  await view.push(failed);
  await act(async () =>
    view.requests[0]?.reject(
      new BridgeError("INVALID_RESPONSE", "invalid server list"),
    ),
  );
  expect(text(view.host)).toContain("同步失败，保留");
  expect(view.errors).toEqual([]);
  await click(button(view.host, "重新同步"));
  // 本次没有新的同步失败快照，不能拿上一次的 fetchFailed 掩盖坏的 IPC 应答。
  await act(async () =>
    view.requests[1]?.reject(
      new BridgeError("INVALID_RESPONSE", "malformed IPC reply"),
    ),
  );
  expect(view.errors).toEqual(["INVALID_RESPONSE"]);
  expect(button(view.host, "重新同步")?.disabled).toBe(false);
});

test("同账户换设备不重挂组件时，也清掉旧请求现场", async () => {
  const initial = snapshot({
    phase: "signedIn",
    planner: null,
    plannerSync: NEVER,
  });
  const view = await mounted(initial);
  const next = snapshot({
    phase: "signedIn",
    planner: null,
    plannerSync: NEVER,
  });
  if (next.session.phase !== "signedIn") throw new Error("missing session");
  next.session = {
    ...next.session,
    device: { ...next.session.device, id: "new-device" },
  };
  await view.push(next);
  expect(view.requests).toHaveLength(2);
  await act(async () =>
    view.requests[0]?.reject(new BridgeError("UNAUTHORIZED", "old session")),
  );
  expect(view.errors).toEqual([]);
  expect(button(view.host, "重新同步")?.disabled).toBe(true);
  await act(async () => view.requests[1]?.resolve(next));
  expect(button(view.host, "重新同步")?.disabled).toBe(false);
});

test("旧账户的迟到写入失败不会关闭新账户草稿或向它报错", async () => {
  const initial = snapshot({ phase: "signedIn" });
  const view = await mounted(initial);
  const writing = deferred<Snapshot>();
  view.source.reminderCreate = () => writing.promise;
  await click(button(view.host, "新建提醒"));
  await fill(view.host, "标题", "旧账户的提醒");
  await fill(view.host, "到点时间", "2026-11-26T09:07");
  await click(button(view.host, "保存"));
  expect(button(view.host, "保存")?.disabled).toBe(true);
  const next = snapshot({ phase: "signedIn" });
  if (next.session.phase !== "signedIn") throw new Error("missing session");
  next.session = {
    ...next.session,
    account: { ...ACCOUNT, id: "another-account" },
  };
  await view.push(next);
  await click(button(view.host, "新建提醒"));
  await fill(view.host, "标题", "新账户的草稿");
  await act(async () =>
    writing.reject(new BridgeError("UNREACHABLE", "late failure")),
  );
  expect(field(view.host, "标题").value).toBe("新账户的草稿");
  expect(button(view.host, "保存")?.disabled).toBe(false);
  expect(view.errors).toEqual([]);
});

test("新同步字典的键和插值变量成对维护", () => {
  expect(Object.keys(en).sort()).toEqual(Object.keys(zhCN).sort());
  for (const key of Object.keys(en) as (keyof typeof en)[]) {
    const variables = (value: string) => value.match(/\{\{[^}]+\}\}/g) ?? [];
    expect(en[key].trim().length).toBeGreaterThan(0);
    expect(variables(en[key])).toEqual(variables(zhCN[key]));
  }
});
