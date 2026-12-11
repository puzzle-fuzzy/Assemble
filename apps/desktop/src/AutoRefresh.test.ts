import { afterEach, expect, test } from "bun:test";
import {
  observeAutoRefresh,
  useAutoRefresh,
} from "@assemble/ui/hooks/use-auto-refresh";
import { invalidateContent } from "@assemble/ui/lib/content-changes";
import { act, createElement, useEffect, useState } from "react";
import { cleanup, render } from "./test-support/dom";

const releases: (() => void)[] = [];
const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
afterEach(async () => {
  await cleanup();
  for (const release of releases.splice(0)) release();
  Object.defineProperty(document, "visibilityState", {
    configurable: true,
    value: "visible",
  });
});
function watch(read: (signal: AbortSignal) => Promise<unknown>) {
  const stop = observeAutoRefresh(read, {
    resources: ["memos"],
    retryDelay: 10,
  });
  releases.push(stop);
  return stop;
}
type ReaderState = { active: boolean; identity: string };
function Reader({
  read,
  register,
}: {
  read: (identity: string, signal: AbortSignal) => Promise<void>;
  register: (update: (state: ReaderState) => void) => void;
}) {
  const [state, setState] = useState<ReaderState>({
    active: false,
    identity: "one",
  });
  useEffect(() => {
    register(setState);
  }, [register]);
  useAutoRefresh((signal) => read(state.identity, signal), state);
  return null;
}

test("变化触发读取，网络恢复立即补齐，只有失败才退避重试", async () => {
  let calls = 0;
  watch(async () => {
    calls++;
    if (calls === 1) throw new Error("offline");
  });
  invalidateContent(["memos"]);
  const deadline = Date.now() + 1_000;
  while (calls < 2 && Date.now() < deadline) await sleep(5);
  expect(calls).toBeGreaterThanOrEqual(2);
  const before = calls;
  window.dispatchEvent(new Event("online"));
  await sleep(0);
  expect(calls).toBe(before + 1);
});

test("健康空闲时没有定时读取，不相关类别不触发，连续变化合并", async () => {
  let calls = 0;
  watch(async () => {
    calls++;
  });
  await sleep(35);
  expect(calls).toBe(0);
  invalidateContent(["drive"]);
  await sleep(0);
  expect(calls).toBe(0);
  invalidateContent(["memos"]);
  invalidateContent(["memos"]);
  await sleep(0);
  expect(calls).toBe(1);
  await sleep(35);
  expect(calls).toBe(1);
});

test("读取期间再有变化，取消旧结果并在结束后补读", async () => {
  const pending = Promise.withResolvers<void>();
  const signals: AbortSignal[] = [];
  watch(async (signal) => {
    signals.push(signal);
    if (signals.length === 1) await pending.promise;
  });
  invalidateContent(["memos"]);
  await sleep(0);
  invalidateContent(["memos"]);
  expect(signals[0]?.aborted).toBe(true);
  pending.resolve();
  await sleep(0);
  expect(signals).toHaveLength(2);
});

test("慢请求期间多次焦点及网络事件不叠加读取，停止后不再重试", async () => {
  let calls = 0;
  let signal: AbortSignal | undefined;
  const pending = Promise.withResolvers<void>();
  const stop = watch(async (current) => {
    calls++;
    signal = current;
    await pending.promise;
  });
  window.dispatchEvent(new Event("focus"));
  window.dispatchEvent(new Event("focus"));
  window.dispatchEvent(new Event("online"));
  await sleep(30);
  expect(calls).toBe(1);
  stop();
  expect(signal?.aborted).toBe(true);
  pending.resolve();
  await sleep(20);
  window.dispatchEvent(new Event("focus"));
  expect(calls).toBe(1);
});

test("页面隐藏期间暂停读取，恢复可见后立即对账", async () => {
  Object.defineProperty(document, "visibilityState", {
    configurable: true,
    value: "hidden",
  });
  let calls = 0;
  watch(async () => {
    calls++;
  });
  window.dispatchEvent(new Event("online"));
  await sleep(25);
  expect(calls).toBe(0);
  Object.defineProperty(document, "visibilityState", {
    configurable: true,
    value: "visible",
  });
  document.dispatchEvent(new Event("visibilitychange"));
  await sleep(0);
  expect(calls).toBe(1);
});

test("切回保留的面板立即同步，来源切换取消旧读取，迟到结果不写入新来源", async () => {
  const pending: {
    signal: AbortSignal;
    reply: ReturnType<typeof Promise.withResolvers<void>>;
  }[] = [];
  const received: string[] = [];
  let update!: (state: ReaderState) => void;
  await render(
    createElement(Reader, {
      read: async (identity, signal) => {
        const reply = Promise.withResolvers<void>();
        pending.push({ signal, reply });
        await reply.promise;
        if (!signal.aborted) received.push(identity);
      },
      register: (apply) => {
        update = apply;
      },
    }),
  );
  await act(async () => update({ active: true, identity: "one" }));
  expect(pending).toHaveLength(1);
  await act(async () => update({ active: true, identity: "two" }));
  expect(pending[0]?.signal.aborted).toBe(true);
  await act(async () => {
    window.dispatchEvent(new Event("online"));
  });
  expect(pending).toHaveLength(2);
  await act(async () => {
    for (const request of pending) request.reply.resolve();
  });
  expect(received).toEqual(["two"]);
});
