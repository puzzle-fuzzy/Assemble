import { afterEach, expect, test } from "bun:test";
import type { MediaEntry, MediaList } from "@assemble/media";
import { createBrowserMediaClient } from "@assemble/media/browser-client";
import type { MediaClient } from "@assemble/media/client";
import { MediaWorkspace } from "@assemble/media/components/workspace";
import { act } from "react";
import samples from "../../../packages/media/contract/snapshots.json";
import {
  button,
  cleanup,
  click,
  errorToastText,
  render,
  settle,
  text,
  typeInto,
} from "./test-support/dom";

const originalObserver = globalThis.IntersectionObserver;
afterEach(async () => {
  await cleanup();
  globalThis.IntersectionObserver = originalObserver;
});
const entry = (id: string): MediaEntry =>
  ({ ...samples.entries[0], id, title: id }) as MediaEntry;
const page = (index: number, ids: string[], total = 60): MediaList => ({
  ...samples.listing,
  items: ids.map(entry),
  page: index,
  pageSize: 24,
  total,
});
function client(overrides: Partial<MediaClient>): MediaClient {
  return {
    ...createBrowserMediaClient("shared"),
    capabilities: async () => ({
      ...samples.capabilities,
      canMaintainShared: true,
    }),
    ...overrides,
  };
}
const view = (source: MediaClient) => (
  <MediaWorkspace
    accountKey="one"
    client={source}
    imageLoader={async () => "data:image/png;base64,YQ=="}
    canEdit
    presentation="grid"
  />
);

test("自动同步完整已加载范围，保留旧卡片直到新名单就绪，并移除已经删除的条目", async () => {
  let updating = false;
  const first = later<MediaList>();
  const requests: number[] = [];
  const source = client({
    list: async (query) => {
      const index = query?.page ?? 1;
      requests.push(index);
      if (updating)
        return index === 1 ? first.promise : page(2, ["保留", "新影片"], 48);
      return page(
        index,
        index === 1 ? ["旧甲", "旧乙"] : ["保留", "待删除"],
        60,
      );
    },
  });
  const result = await render(view(source));
  await settle();
  await click(button(result.host, "加载更多"));
  updating = true;
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
  expect(text(result.host)).toContain("待删除");
  expect(text(result.host)).toContain("旧甲");
  await act(async () => first.resolve(page(1, ["新甲", "新乙"], 48)));
  await settle();
  expect(requests).toEqual([1, 2, 1, 2]);
  expect(text(result.host)).toContain("新甲");
  expect(text(result.host)).toContain("新影片");
  expect(text(result.host)).not.toContain("待删除");
  expect(button(result.host, "刷新")).toBeUndefined();
});

test("后台对账发现授权失效时清掉已显示内容并转交登录处理", async () => {
  let expired = false;
  const failures: string[] = [];
  const source = client({
    list: async () => {
      if (expired) throw { status: 401 };
      return page(1, ["账户影片"], 1);
    },
  });
  const result = await render(
    <MediaWorkspace
      accountKey="one"
      client={source}
      imageLoader={async () => ""}
      presentation="grid"
      onAccessFailure={(value) => failures.push(value)}
      canEdit={false}
    />,
  );
  await settle();
  expired = true;
  await act(async () => {
    window.dispatchEvent(new Event("online"));
  });
  await settle();
  expect(text(result.host)).not.toContain("账户影片");
  expect(failures).toEqual(["signedOut"]);
});

test("连续自动对账未变化的条目不会重新读取封面", async () => {
  let images = 0;
  const source = client({
    list: async () => {
      const result = page(1, ["不变影片"], 1);
      const first = result.items[0];
      if (!first) throw new Error("MISSING_ENTRY");
      first.poster = {
        assetId: "poster-stable",
        width: 200,
        height: 300,
        contentType: "image/png",
      };
      return result;
    },
  });
  await render(
    <MediaWorkspace
      accountKey="one"
      client={source}
      presentation="grid"
      canEdit={false}
      imageLoader={async () => {
        images++;
        return "data:image/png;base64,YQ==";
      }}
    />,
  );
  await settle();
  expect(images).toBe(1);
  for (let round = 0; round < 2; round++) {
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    await settle();
  }
  expect(images).toBe(1);
});
function later<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

test("影视先显示持久缓存，后台更新失败仍保留内容，重试采用最新名单", async () => {
  const fresh = later<MediaList>();
  let failing = true;
  const source = client({
    cachedList: async () => page(1, ["缓存影片"]),
    list: async () => {
      await fresh.promise;
      if (failing) throw new Error("private network diagnostic");
      return page(1, ["最新影片"]);
    },
  });
  const result = await render(view(source));
  await settle();
  expect(text(result.host)).toContain("缓存影片");
  expect(button(result.host, "下一页")).toBeUndefined();
  await act(async () => fresh.resolve(page(1, [])));
  await settle();
  expect(text(result.host)).toContain("缓存影片");
  expect(errorToastText()).not.toContain("private network diagnostic");
  failing = false;
  await click(button(result.host, "重试"));
  expect(text(result.host)).toContain("最新影片");
  expect(text(result.host)).not.toContain("缓存影片");
});

test("滚动接近末尾只请求一批，追加时去重，失败保留旧卡片和重试页码", async () => {
  const observers: { target: Element; notify: () => void; active: boolean }[] =
    [];
  globalThis.IntersectionObserver = class {
    observed?: (typeof observers)[number];
    constructor(private callback: IntersectionObserverCallback) {}
    observe(target: Element) {
      const observed = {
        target,
        active: true,
        notify: () =>
          this.callback(
            [{ target, isIntersecting: true } as IntersectionObserverEntry],
            this as unknown as IntersectionObserver,
          ),
      };
      this.observed = observed;
      observers.push(observed);
    }
    disconnect() {
      if (this.observed) this.observed.active = false;
    }
  } as unknown as typeof IntersectionObserver;
  const second = later<MediaList>();
  const requests: number[] = [];
  let failing = false;
  const source = client({
    list: async (query) => {
      const index = query?.page ?? 1;
      requests.push(index);
      if (index === 1) return page(1, ["甲", "乙"]);
      if (index === 2) return second.promise;
      if (failing) throw new Error("temporary");
      return page(3, ["丁"]);
    },
  });
  const result = await render(view(source));
  await settle();
  const sentinel = observers.find((item) =>
    item.target.contains(button(result.host, "加载更多") ?? null),
  );
  expect(sentinel).toBeDefined();
  await act(async () => {
    sentinel?.notify();
    sentinel?.notify();
  });
  expect(requests).toEqual([1, 2]);
  expect(text(result.host)).toContain("甲");
  await act(async () => second.resolve(page(2, ["乙", "丙"])));
  await settle();
  expect(result.host.querySelectorAll("ul[aria-label] > li")).toHaveLength(3);
  failing = true;
  await click(button(result.host, "加载更多"));
  expect(text(result.host)).toContain("丙");
  failing = false;
  await click(button(result.host, "重试"));
  expect(requests).toEqual([1, 2, 3, 3]);
  expect(text(result.host)).toContain("丁");
  expect(button(result.host, "加载更多")).toBeUndefined();
});

test("筛选立即隔离旧名单并取消旧请求，迟到结果不能混入新查询", async () => {
  const old = later<MediaList>();
  let oldSignal: AbortSignal | undefined;
  const source = client({
    cachedList: async (query) => (query.q ? null : page(1, ["旧缓存"])),
    list: async (query, signal) => {
      if (query?.q) return page(1, ["新搜索"], 1);
      oldSignal = signal;
      return old.promise;
    },
  });
  const result = await render(view(source));
  await settle();
  expect(text(result.host)).toContain("旧缓存");
  await typeInto(result.host, "目标");
  await click(button(result.host, "搜索"));
  expect(oldSignal?.aborted).toBe(true);
  expect(text(result.host)).toContain("新搜索");
  await act(async () => old.resolve(page(1, ["迟到结果"])));
  await settle();
  expect(text(result.host)).not.toContain("旧缓存");
  expect(text(result.host)).not.toContain("迟到结果");
});

test("首张封面优先读取，其余封面接近滚动视口才请求服务端缩略图", async () => {
  const observed: { target: Element; notify: () => void }[] = [];
  globalThis.IntersectionObserver = class {
    constructor(private callback: IntersectionObserverCallback) {}
    observe(target: Element) {
      observed.push({
        target,
        notify: () =>
          this.callback(
            [{ target, isIntersecting: true } as IntersectionObserverEntry],
            this as unknown as IntersectionObserver,
          ),
      });
    }
    disconnect() {}
  } as unknown as typeof IntersectionObserver;
  const requested: string[] = [];
  const source = client({
    list: async () => ({
      ...page(1, ["甲", "乙"], 2),
      items: ["甲", "乙"].map((id) => ({
        ...entry(id),
        poster: {
          assetId: id,
          width: 800,
          height: 1200,
          contentType: "image/jpeg",
        },
      })),
    }),
  });
  const result = await render(
    <MediaWorkspace
      accountKey="one"
      client={source}
      imageLoader={async (image, variant) => {
        requested.push(`${image.assetId}:${variant}`);
        return "data:image/png;base64,YQ==";
      }}
      canEdit
      presentation="grid"
    />,
  );
  await settle();
  expect(requested).toEqual(["甲:360"]);
  expect(result.host.querySelector("img")?.getAttribute("fetchpriority")).toBe(
    "high",
  );
  const frame = observed.find(
    (item) => item.target.getAttribute("data-image-state") === "loading",
  );
  await act(async () => frame?.notify());
  await settle();
  expect(requested).toEqual(["甲:360", "乙:360"]);
});
