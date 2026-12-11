import { afterEach, expect, test } from "bun:test";
import { useBrowserContentChanges } from "@assemble/ui/hooks/use-browser-content-changes";
import {
  ContentRevisionObserver,
  contentResources,
  isContentRevisions,
  subscribeContent,
} from "@assemble/ui/lib/content-changes";
import { act } from "react";
import contentFixture from "../../ios/Fixtures/content.json";
import { cleanup, render } from "./test-support/dom";

const original = Object.getOwnPropertyDescriptor(globalThis, "EventSource");
const sources: Source[] = [];
const releases: (() => void)[] = [];
class Source extends EventTarget {
  static CLOSED = 2;
  readyState = 1;
  closed = false;
  constructor(readonly url: string) {
    super();
    sources.push(this);
  }
  close() {
    this.closed = true;
    this.readyState = 2;
  }
  frame(type: string, value: unknown) {
    this.dispatchEvent(new MessageEvent(type, { data: JSON.stringify(value) }));
  }
}
function Reader({ account = "owner" }: { account?: string }) {
  useBrowserContentChanges(account);
  return null;
}
afterEach(async () => {
  await cleanup();
  sources.length = 0;
  for (const release of releases.splice(0)) release();
  if (original) Object.defineProperty(globalThis, "EventSource", original);
  else Reflect.deleteProperty(globalThis, "EventSource");
  Object.defineProperty(document, "visibilityState", {
    configurable: true,
    value: "visible",
  });
});

test("网页单流接收具名变化、重连补齐，心跳与未知类别不读取", async () => {
  Object.defineProperty(globalThis, "EventSource", {
    configurable: true,
    value: Source,
  });
  let memos = 0;
  let session = 0;
  releases.push(
    subscribeContent(["memos"], () => memos++),
    subscribeContent(["session"], () => session++),
  );
  const view = await render(<Reader />);
  const stream = sources[0];
  expect(sources).toHaveLength(1);
  expect(stream?.url).toBe("/v1/changes");
  stream?.frame("ready", { accountId: "owner" });
  expect(memos).toBe(1);
  expect(session).toBe(0);
  stream?.frame("content_changed", {
    type: "content_changed",
    resource: "memos",
  });
  expect(memos).toBe(2);
  stream?.frame("content_changed", { resource: "unknown" });
  stream?.frame("ping", {});
  expect(memos).toBe(2);
  stream?.frame("ready", { accountId: "owner" });
  expect(memos).toBe(3);
  stream?.frame("ready", { accountId: "another" });
  expect(memos).toBe(3);
  expect(session).toBe(1);
  await view.unmount();
  expect(stream?.closed).toBe(true);
  stream?.frame("content_changed", { resource: "memos" });
  expect(memos).toBe(3);
});

test("网页隐藏关闭流，恢复重新订阅，失效会话停止原连接", async () => {
  Object.defineProperty(globalThis, "EventSource", {
    configurable: true,
    value: Source,
  });
  let session = 0;
  releases.push(subscribeContent(["session"], () => session++));
  await render(<Reader />);
  Object.defineProperty(document, "visibilityState", {
    configurable: true,
    value: "hidden",
  });
  await act(async () => document.dispatchEvent(new Event("visibilitychange")));
  expect(sources[0]?.closed).toBe(true);
  expect(sources).toHaveLength(1);
  Object.defineProperty(document, "visibilityState", {
    configurable: true,
    value: "visible",
  });
  await act(async () => document.dispatchEvent(new Event("visibilitychange")));
  expect(sources).toHaveLength(2);
  sources[1]?.frame("auth_changed", {});
  expect(sources[1]?.closed).toBe(true);
  expect(session).toBe(1);
});

test("原生快照类别修订只在同一账户递进时通知，跨账户不采用旧修订", () => {
  expect(contentFixture.resources).toEqual([...contentResources]);
  const observer = new ContentRevisionObserver();
  let calls = 0;
  releases.push(subscribeContent(["memos"], () => calls++));
  observer.apply("one", {});
  observer.apply("one", { memos: "1" });
  observer.apply("one", { memos: "1" });
  observer.apply("one", { memos: "3" });
  expect(calls).toBe(2);
  observer.apply("two", { memos: "8" });
  observer.apply(null, {});
  expect(calls).toBe(2);
  expect(isContentRevisions({ memos: "18446744073709551615" })).toBe(true);
  expect(isContentRevisions({ memos: "18446744073709551616" })).toBe(false);
  expect(isContentRevisions({ unknown: "1" })).toBe(false);
});
