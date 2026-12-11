import { afterEach, beforeEach, expect, mock, test } from "bun:test";
import { setLanguage } from "@assemble/display";
import { act, useState } from "react";
import samples from "../contract/dht.json";
import { DhtPage } from "./components/dht-page";
import type { AdminSession } from "./lib/api";
import type { DhtDetails, DhtStatus } from "./lib/dht-api";
import en from "./locales/dht.en.json";
import zh from "./locales/dht.zh-CN.json";
import {
  adminLocation,
  button,
  cleanup,
  click,
  errorToastText,
  render,
  search,
  settle,
  waitFor,
  waitForText,
} from "./test-support/dom";

const session: AdminSession = {
  account: {
    id: "admin",
    displayName: "管理员",
    email: "admin@example.test",
    avatarUrl: null,
  },
  csrfToken: "synthetic-csrf",
};
const originalFetch = globalThis.fetch;
let restoreLocation: () => void;
const requests: { path: string; init?: RequestInit }[] = [];
let handle: (path: string, init?: RequestInit) => Response | Promise<Response>;
function json(value: unknown, status = 200) {
  return new Response(JSON.stringify(value), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

async function enter(input: HTMLInputElement, value: string) {
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )?.set?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function openQuery(host: HTMLElement) {
  await click(button(host, "查询哈希"));
  const dialog = document.querySelector('[role="dialog"]') as HTMLElement;
  return { dialog, input: dialog.querySelector("input") as HTMLInputElement };
}

function heldResponse() {
  let resolve!: (value: Response) => void;
  const promise = new Promise<Response>((accept) => {
    resolve = accept;
  });
  return { promise, resolve };
}

const detailReads = () =>
  requests.filter(({ path }) => path.includes("/observations/"));
const writes = () => requests.filter(({ init }) => init?.method === "POST");

function SessionFixture({
  register,
  onAccessFailure,
}: {
  register: (replace: (value: AdminSession) => void) => void;
  onAccessFailure: () => void;
}) {
  const [current, setCurrent] = useState(session);
  register(setCurrent);
  return <DhtPage session={current} onAccessFailure={onAccessFailure} />;
}
function normal(path: string) {
  if (path.endsWith("/status")) return json(samples.status);
  if (path.includes("/observations?"))
    return json({
      items: [samples.detail],
      total: 1,
      page: 1,
      pageSize: Number(
        new URL(path, "http://localhost").searchParams.get("pageSize") ?? 20,
      ),
    });
  if (path.includes("/observations/")) return json(samples.detail);
  return json({}, 404);
}

async function chooseMode(host: HTMLElement, current: string, action: string) {
  await act(async () => {
    const trigger = button(host, current);
    trigger.focus();
    trigger.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
    );
  });
  await waitFor(
    () => Boolean(document.querySelector('[role="menuitem"]')),
    "采集操作菜单",
  );
  const option = [
    ...document.querySelectorAll<HTMLElement>('[role="menuitem"]'),
  ].find((item) => item.textContent?.trim() === action);
  if (!option) throw new Error(`找不到采集操作：${action}`);
  await click(option);
}
beforeEach(async () => {
  restoreLocation = adminLocation("/admin/#dht");
  requests.length = 0;
  handle = normal;
  await setLanguage("zh-CN");
  globalThis.fetch = mock(
    async (input: RequestInfo | URL, init?: RequestInit) => {
      const path = String(input);
      requests.push({ path, init });
      return handle(path, init);
    },
  ) as unknown as typeof fetch;
});
afterEach(async () => {
  await cleanup();
  restoreLocation();
  globalThis.fetch = originalFetch;
});

test("Rust and browser samples share metadata and complete translation keys", () => {
  const detail: DhtDetails = { ...samples.detail, status: "verified" };
  const status: DhtStatus = { ...samples.status, mode: "collecting" };
  expect(detail.files[0]?.length).toBe(3);
  expect(status.metadataBudgetBytes).toBe(536870912);
  const keys = (value: object): string[] =>
    Object.entries(value)
      .flatMap(([key, child]) =>
        typeof child === "object" && child !== null
          ? keys(child).map((nested) => `${key}.${nested}`)
          : [key],
      )
      .sort();
  expect(keys(en)).toEqual(keys(zh));
});

test("a pasted known magnet opens the returned files with one read and no enqueue", async () => {
  const host = await render(
    <DhtPage session={session} onAccessFailure={() => {}} />,
  );
  await waitForText(host, "sample.txt");
  const { input } = await openQuery(host);
  await enter(
    input,
    `magnet:?xt=urn:btih:${samples.detail.id.toUpperCase()}&tr=https://tracker.example.test/private&dn=ignored`,
  );
  await waitForText(
    document.querySelector('[role="dialog"]') as HTMLElement,
    "文件清单",
  );
  expect(detailReads().map(({ path }) => path)).toEqual([
    `/v1/admin/dht/observations/${samples.detail.id}`,
  ]);
  expect(writes()).toHaveLength(0);
  const dialog = document.querySelector('[role="dialog"]') as HTMLElement;
  expect(dialog.textContent).toContain(samples.detail.files[0]?.path.join("/"));
  await click(button(dialog, "刷新"));
  await waitFor(() => detailReads().length === 2, "人工刷新已有详情");
  expect(writes()).toHaveLength(0);
});

test.each(["pending", "fetching"] as const)(
  "pasting a %s record shows its actual state without another resolution",
  async (status) => {
    handle = (path) =>
      path.includes("/observations/")
        ? json({ ...samples.detail, status, name: null, files: [] })
        : normal(path);
    const host = await render(
      <DhtPage session={session} onAccessFailure={() => {}} />,
    );
    await waitForText(host, "sample.txt");
    const { input } = await openQuery(host);
    await enter(input, samples.detail.id);
    const dialog = document.querySelector('[role="dialog"]') as HTMLElement;
    await waitForText(dialog, zh.statuses[status]);
    expect(dialog.textContent).not.toContain("已验证");
    expect(detailReads()).toHaveLength(1);
    expect(writes()).toHaveLength(0);
  },
);

test.each([true, false])(
  "stopped DHT still reads existing records and explains why a miss cannot enqueue (enabled=%s)",
  async (enabled) => {
    const missing = "b".repeat(40);
    handle = (path) => {
      if (path.endsWith("/status"))
        return json({ ...samples.status, enabled, mode: "stopped" });
      if (path.endsWith(`/observations/${missing}`)) return json({}, 404);
      return normal(path);
    };
    const host = await render(
      <DhtPage session={session} onAccessFailure={() => {}} />,
    );
    await waitForText(host, "sample.txt");
    expect(button(host, "查询哈希").disabled).toBe(false);
    const first = await openQuery(host);
    await enter(first.input, samples.detail.id);
    const detail = document.querySelector('[role="dialog"]') as HTMLElement;
    await waitForText(detail, "文件清单");
    await click(button(detail, "关闭"));
    const second = await openQuery(host);
    await enter(second.input, missing);
    await waitForText(second.dialog, "尚未收录");
    expect(second.dialog.textContent).toContain(zh.queryStopped);
    expect(second.input.value).toBe(missing);
    expect(button(second.dialog, "查询元数据").disabled).toBe(true);
    expect(second.dialog.textContent).not.toContain(zh.errors.unavailable);
    expect(writes()).toHaveLength(0);
  },
);

test("a cache miss waits for an explicit CSRF-protected query and uses its returned details", async () => {
  const missing = "a".repeat(40);
  handle = (path) => {
    if (path.endsWith(`/observations/${missing}`)) return json({}, 404);
    if (path.endsWith("/query"))
      return json({ ...samples.detail, id: missing, name: "new metadata" });
    return normal(path);
  };
  const host = await render(
    <DhtPage session={session} onAccessFailure={() => {}} />,
  );
  await waitForText(host, "sample.txt");
  const { input, dialog } = await openQuery(host);
  await enter(input, missing);
  await waitForText(dialog, "尚未收录");
  expect(writes()).toHaveLength(0);
  expect(button(dialog, "查询元数据").disabled).toBe(false);
  await click(button(dialog, "查询元数据"));
  const detail = document.querySelector('[role="dialog"]') as HTMLElement;
  await waitForText(detail, "new metadata");
  expect(detail.textContent).toContain("文件清单");
  expect(detailReads()).toHaveLength(1);
  expect(writes()).toHaveLength(1);
  const written = writes()[0];
  expect(JSON.parse(String(written?.init?.body))).toEqual({ query: missing });
  expect(new Headers(written?.init?.headers).get("X-CSRF-Token")).toBe(
    session.csrfToken,
  );
});

test("a stopped DHT lookup failure can retry the same hash using only reads", async () => {
  let attempts = 0;
  handle = (path) => {
    if (path.endsWith("/status"))
      return json({ ...samples.status, mode: "stopped" });
    if (path.includes("/observations/")) {
      attempts++;
      return attempts === 1 ? json({}, 503) : json(samples.detail);
    }
    return normal(path);
  };
  const host = await render(
    <DhtPage session={session} onAccessFailure={() => {}} />,
  );
  await waitForText(host, "sample.txt");
  const { dialog, input } = await openQuery(host);
  await enter(input, samples.detail.id);
  await waitFor(
    () => errorToastText().includes(zh.errors.unavailable),
    "错误 toast",
  );
  expect(dialog.textContent).not.toContain("尚未收录");
  expect(button(dialog, "查询元数据").disabled).toBe(true);
  expect(detailReads()).toHaveLength(1);
  await click(button(dialog, zh.queryRetryLookup));
  const detail = document.querySelector('[role="dialog"]') as HTMLElement;
  await waitForText(detail, "文件清单");
  expect(detail.textContent).not.toContain(zh.errors.unavailable);
  expect(detailReads().map(({ path }) => path)).toEqual([
    `/v1/admin/dht/observations/${samples.detail.id}`,
    `/v1/admin/dht/observations/${samples.detail.id}`,
  ]);
  expect(writes()).toHaveLength(0);
});

test.each(["failed", "invalid", "not_found", "deferred"] as const)(
  "pasting an existing %s record preserves an explicit retry",
  async (status) => {
    handle = (path) => {
      if (path.includes("/observations/"))
        return json({ ...samples.detail, status, name: null, files: [] });
      if (path.endsWith("/query"))
        return json({ ...samples.detail, status: "pending", files: [] });
      return normal(path);
    };
    const host = await render(
      <DhtPage session={session} onAccessFailure={() => {}} />,
    );
    await waitForText(host, "sample.txt");
    const { dialog, input } = await openQuery(host);
    await enter(input, samples.detail.id);
    await waitForText(dialog, `已有记录：${zh.statuses[status]}`);
    expect(input.value).toBe(samples.detail.id);
    expect(button(dialog, "查询元数据").disabled).toBe(false);
    expect(writes()).toHaveLength(0);
    await click(button(dialog, "查询元数据"));
    await waitForText(
      document.querySelector('[role="dialog"]') as HTMLElement,
      "待解析",
    );
    expect(writes()).toHaveLength(1);
    expect(detailReads()).toHaveLength(1);
  },
);

test.each(["loading", "ready"] as const)(
  "a same-hash retry result replaces a detail GET that is %s without another read",
  async (getState) => {
    const posted = heldResponse();
    const read = heldResponse();
    const stale = { ...samples.detail, name: "obsolete GET", status: "failed" };
    handle = (path) => {
      if (path.includes("/observations?"))
        return json({
          items: [{ ...samples.detail, status: "failed" }],
          total: 1,
          page: 1,
          pageSize: 20,
        });
      if (path.includes("/observations/")) return read.promise;
      if (path.endsWith("/query")) return posted.promise;
      return normal(path);
    };
    const host = await render(
      <DhtPage session={session} onAccessFailure={() => {}} />,
    );
    await waitForText(host, "sample.txt");
    await click(button(host, "重新解析：sample.txt"));
    await waitFor(() => writes().length === 1, "重试等待 POST 返回");
    await click(button(host, "sample.txt"));
    await waitFor(() => detailReads().length === 1, "同一哈希的详情 GET");
    const dialog = document.querySelector('[role="dialog"]') as HTMLElement;
    if (getState === "ready") {
      await act(async () => read.resolve(json(stale)));
      await waitForText(dialog, "obsolete GET");
    }
    await act(async () =>
      posted.resolve(
        json({
          ...samples.detail,
          name: "retry accepted",
          status: "pending",
          files: [],
        }),
      ),
    );
    await waitForText(dialog, "retry accepted");
    expect(dialog.textContent).toContain("待解析");
    expect(dialog.textContent).not.toContain("obsolete GET");
    expect(detailReads()[0]?.init?.signal?.aborted).toBe(true);
    if (getState === "loading") {
      // 即使 GET 忽略取消并最后到达，也不能覆盖 POST 已返回的同哈希新状态。
      await act(async () => read.resolve(json(stale)));
      await settle();
      expect(dialog.textContent).toContain("retry accepted");
      expect(dialog.textContent).not.toContain("obsolete GET");
    }
    expect(detailReads()).toHaveLength(1);
    expect(writes()).toHaveLength(1);
  },
);

test("same-hash magnet edits reuse one lookup and never put tracker hints in its URL", async () => {
  const reply = heldResponse();
  handle = (path) =>
    path.includes("/observations/") ? reply.promise : normal(path);
  const host = await render(
    <DhtPage session={session} onAccessFailure={() => {}} />,
  );
  await waitForText(host, "sample.txt");
  const { input } = await openQuery(host);
  const magnet = `magnet:?xt=urn:btih:${samples.detail.id}`;
  await enter(input, magnet);
  await waitFor(() => detailReads().length === 1, "只读查询");
  await enter(
    input,
    `${magnet}&tr=https://tracker.example.test/private&dn=new`,
  );
  expect(detailReads()).toHaveLength(1);
  expect(detailReads()[0]?.init?.signal?.aborted).toBe(false);
  expect(detailReads()[0]?.path).toBe(
    `/v1/admin/dht/observations/${samples.detail.id}`,
  );
  await act(async () => reply.resolve(json(samples.detail)));
  await waitForText(
    document.querySelector('[role="dialog"]') as HTMLElement,
    "文件清单",
  );
  expect(detailReads()).toHaveLength(1);
  expect(writes()).toHaveLength(0);
});

test("a conflicting magnet aborts its earlier lookup even if that response ignores cancellation", async () => {
  const reply = heldResponse();
  handle = (path) =>
    path.includes("/observations/") ? reply.promise : normal(path);
  const host = await render(
    <DhtPage session={session} onAccessFailure={() => {}} />,
  );
  await waitForText(host, "sample.txt");
  const { input, dialog } = await openQuery(host);
  const magnet = `magnet:?xt=urn:btih:${samples.detail.id}`;
  await enter(input, magnet);
  await waitFor(() => detailReads().length === 1, "首个查询");
  const conflicting = `${magnet}&xt=urn:btih:${"b".repeat(40)}`;
  await enter(input, conflicting);
  expect(detailReads()[0]?.init?.signal?.aborted).toBe(true);
  await act(async () => reply.resolve(json(samples.detail)));
  await settle();
  expect(input.value).toBe(conflicting);
  expect(dialog.textContent).not.toContain("文件清单");
  expect(detailReads()).toHaveLength(1);
  expect(writes()).toHaveLength(0);
});

test("out-of-order lookup results cannot replace the newer hash", async () => {
  const first = heldResponse();
  const second = heldResponse();
  const nextHash = "b".repeat(40);
  handle = (path) => {
    if (path.endsWith(`/observations/${samples.detail.id}`))
      return first.promise;
    if (path.endsWith(`/observations/${nextHash}`)) return second.promise;
    return normal(path);
  };
  const host = await render(
    <DhtPage session={session} onAccessFailure={() => {}} />,
  );
  await waitForText(host, "sample.txt");
  const { input } = await openQuery(host);
  await enter(input, samples.detail.id);
  await waitFor(() => detailReads().length === 1, "旧查询");
  await enter(input, nextHash);
  await waitFor(() => detailReads().length === 2, "新查询");
  expect(detailReads()[0]?.init?.signal?.aborted).toBe(true);
  await act(async () =>
    second.resolve(json({ ...samples.detail, id: nextHash, name: "newest" })),
  );
  const detail = document.querySelector('[role="dialog"]') as HTMLElement;
  await waitForText(detail, "newest");
  await act(async () =>
    first.resolve(json({ ...samples.detail, name: "obsolete metadata" })),
  );
  await settle();
  expect(detail.textContent).toContain("newest");
  expect(detail.textContent).not.toContain("obsolete metadata");
  expect(detailReads()).toHaveLength(2);
  expect(writes()).toHaveLength(0);
});

test.each(["close", "unmount", "session"] as const)(
  "a late lookup is ignored after %s",
  async (action) => {
    const reply = heldResponse();
    const denied = mock(() => {});
    let replace!: (value: AdminSession) => void;
    handle = (path) =>
      path.includes("/observations/") ? reply.promise : normal(path);
    const host = await render(
      <SessionFixture
        register={(value) => {
          replace = value;
        }}
        onAccessFailure={denied}
      />,
    );
    await waitForText(host, "sample.txt");
    const { input, dialog } = await openQuery(host);
    await enter(input, samples.detail.id);
    await waitFor(() => detailReads().length === 1, "待返回查询");
    if (action === "close") await click(button(dialog, "关闭"));
    else if (action === "unmount") await cleanup();
    else
      await act(async () =>
        replace({
          ...session,
          account: { ...session.account, id: "new-admin" },
          csrfToken: "new-synthetic-csrf",
        }),
      );
    expect(detailReads()[0]?.init?.signal?.aborted).toBe(true);
    // 传输层未遵守取消并晚到权限错误，也不能影响后来打开的页面或会话。
    await act(async () => reply.resolve(json({}, 403)));
    await settle();
    expect(denied).not.toHaveBeenCalled();
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(writes()).toHaveLength(0);
  },
);

test("editing during an explicit query cancels its late result", async () => {
  const posted = heldResponse();
  const oldHash = "a".repeat(40);
  const nextHash = "b".repeat(40);
  handle = (path) => {
    if (path.endsWith(`/observations/${oldHash}`)) return json({}, 404);
    if (path.endsWith(`/observations/${nextHash}`))
      return json({ ...samples.detail, id: nextHash, name: "new lookup" });
    if (path.endsWith("/query")) return posted.promise;
    return normal(path);
  };
  const host = await render(
    <DhtPage session={session} onAccessFailure={() => {}} />,
  );
  await waitForText(host, "sample.txt");
  const { input, dialog } = await openQuery(host);
  await enter(input, oldHash);
  await waitForText(dialog, "尚未收录");
  await act(async () => {
    const form = dialog.querySelector("form");
    form?.dispatchEvent(
      new Event("submit", { bubbles: true, cancelable: true }),
    );
    form?.dispatchEvent(
      new Event("submit", { bubbles: true, cancelable: true }),
    );
  });
  await waitFor(() => writes().length === 1, "主动查询");
  await enter(input, nextHash);
  expect(writes()[0]?.init?.signal?.aborted).toBe(true);
  const detail = document.querySelector('[role="dialog"]') as HTMLElement;
  await waitForText(detail, "new lookup");
  await act(async () =>
    posted.resolve(json({ ...samples.detail, id: oldHash, name: "old query" })),
  );
  await settle();
  expect(detail.textContent).not.toContain("old query");
  expect(detail.textContent).toContain("new lookup");
  expect(detailReads()).toHaveLength(2);
  expect(writes()).toHaveLength(1);
});

test("uses shared tables, server search, details and English translations", async () => {
  const host = await render(
    <DhtPage session={session} onAccessFailure={() => {}} />,
  );
  await waitForText(host, "sample.txt");
  expect(host.querySelector("table")).not.toBeNull();
  await click(button(host, "sample.txt"));
  await waitFor(
    () => Boolean(document.querySelector('[role="dialog"]')),
    "详情",
  );
  const dialog = document.querySelector('[role="dialog"]') as HTMLElement;
  await waitForText(dialog, "文件清单");
  expect(dialog.textContent).toContain(samples.detail.id);
  await click(button(dialog, "关闭"));
  await search(host, "another");
  expect(requests.some(({ path }) => path.includes("q=another"))).toBe(true);
  await act(async () => {
    await setLanguage("en");
  });
  expect(host.textContent).toContain("Collecting");
  expect(host.textContent).not.toContain("statuses.");
});

test("control writes use CSRF without putting it in a URL", async () => {
  handle = (path, init) =>
    path.endsWith("/control")
      ? json(JSON.parse(String(init?.body)))
      : normal(path);
  const host = await render(
    <DhtPage session={session} onAccessFailure={() => {}} />,
  );
  await waitForText(host, "sample.txt");
  await chooseMode(host, "采集中", "暂停采集");
  const written = requests.find(({ path }) => path.endsWith("/control"));
  expect(written?.init?.method).toBe("POST");
  expect(written?.init?.credentials).toBe("same-origin");
  expect(new Headers(written?.init?.headers).get("X-CSRF-Token")).toBe(
    session.csrfToken,
  );
  expect(JSON.parse(String(written?.init?.body))).toEqual({ mode: "draining" });
  expect(requests.every(({ path }) => !path.includes(session.csrfToken))).toBe(
    true,
  );
});

test("only explicit actions refresh the list, runtime and pending metadata", async () => {
  const originalTimeout = globalThis.setTimeout;
  // 加速经过的时间，让意外保留的周期请求暴露出来，而不用让测试等待半分钟。
  globalThis.setTimeout = ((...arguments_: Parameters<typeof setTimeout>) => {
    arguments_[1] = Math.min(Number(arguments_[1]) || 0, 1);
    return originalTimeout(...arguments_);
  }) as typeof setTimeout;
  handle = (path, init) => {
    if (path.endsWith("/control")) return json(JSON.parse(String(init?.body)));
    if (path.includes("/observations/"))
      return json({ ...samples.detail, status: "fetching" });
    return normal(path);
  };
  const reads = () =>
    requests.filter(({ init }) => !init?.method || init.method === "GET")
      .length;
  async function idle() {
    for (let step = 0; step < 8; step++) await settle();
  }
  try {
    const host = await render(
      <DhtPage session={session} onAccessFailure={() => {}} />,
    );
    await waitForText(host, "sample.txt");
    const initial = reads();
    await idle();
    expect(reads()).toBe(initial);

    await click(button(host, "sample.txt"));
    const dialog = document.querySelector('[role="dialog"]') as HTMLElement;
    await waitForText(dialog, "解析中");
    const withDetail = reads();
    await idle();
    expect(reads()).toBe(withDetail);
    await click(button(dialog, "刷新"));
    await waitFor(() => reads() === withDetail + 1, "手动刷新详情");
    await click(button(dialog, "关闭"));

    await chooseMode(host, "采集中", "暂停采集");
    await waitForText(host, "正在排空队列");
    const afterControl = reads();
    await idle();
    expect(reads()).toBe(afterControl);
    await click(button(host, "刷新"));
    await waitFor(() => reads() === afterControl + 2, "手动刷新列表和状态");
  } finally {
    await cleanup();
    globalThis.setTimeout = originalTimeout;
  }
});

test("runtime diagnostics stay behind a named icon and status buttons open details", async () => {
  const host = await render(
    <DhtPage session={session} onAccessFailure={() => {}} />,
  );
  await waitForText(host, "sample.txt");
  expect(host.textContent).not.toContain("每 30 秒刷新");
  expect(host.textContent).not.toContain("全网热度");
  expect(host.textContent).not.toContain("记录上限");
  expect(host.querySelector("details")).toBeNull();
  expect(host.querySelector('[data-slot="badge"]')).toBeNull();
  await click(button(host, "运行状态"));
  const runtime = document.querySelector('[role="dialog"]') as HTMLElement;
  await waitForText(runtime, "记录上限");
  expect(runtime.textContent).toContain("文件清单存储");
  await click(button(runtime, "关闭"));
  await click(button(host, "已验证"));
  await waitForText(
    document.querySelector('[role="dialog"]') as HTMLElement,
    "文件清单",
  );
});

test("invalid queries show a fixed error and closing details aborts the request", async () => {
  handle = (path) =>
    path.endsWith("/query")
      ? json(
          { error: { code: "INVALID_REQUEST", message: "untrusted secret" } },
          400,
        )
      : normal(path);
  const host = await render(
    <DhtPage session={session} onAccessFailure={() => {}} />,
  );
  await waitForText(host, "sample.txt");
  await click(button(host, "查询哈希"));
  const dialog = document.querySelector('[role="dialog"]') as HTMLElement;
  const input = dialog.querySelector("input") as HTMLInputElement;
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )?.set?.call(input, "bad-hash");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await click(button(dialog, "查询元数据"));
  await waitFor(
    () => errorToastText().includes("请输入有效的 Info-hash"),
    "错误 toast",
  );
  expect(dialog.textContent).not.toContain("untrusted secret");
  await click(button(dialog, "关闭"));
  handle = (path, init) =>
    path.includes("/observations/")
      ? new Promise<Response>((_resolve, reject) => {
          init?.signal?.addEventListener("abort", () =>
            reject(new DOMException("Aborted", "AbortError")),
          );
        })
      : normal(path);
  await click(button(host, "sample.txt"));
  await waitFor(
    () => requests.some(({ path }) => path.includes("/observations/")),
    "详情请求",
  );
  await click(
    button(document.querySelector('[role="dialog"]') as HTMLElement, "关闭"),
  );
  expect(
    [...requests].reverse().find(({ path }) => path.includes("/observations/"))
      ?.init?.signal?.aborted,
  ).toBe(true);
});

test("revoked administrator access returns to the shell", async () => {
  const deny = mock(() => {});
  handle = () => json({}, 403);
  await render(<DhtPage session={session} onAccessFailure={deny} />);
  await waitFor(() => deny.mock.calls.length > 0, "权限失效");
  expect(deny).toHaveBeenCalledWith("forbidden");
});

test("copy confirmation stays visible inside the metadata dialog", async () => {
  const original = Object.getOwnPropertyDescriptor(navigator, "clipboard");
  const copy = mock(async () => {});
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText: copy },
  });
  try {
    const host = await render(
      <DhtPage session={session} onAccessFailure={() => {}} />,
    );
    await waitForText(host, "sample.txt");
    await click(button(host, "sample.txt"));
    const dialog = document.querySelector('[role="dialog"]') as HTMLElement;
    await waitForText(dialog, "文件清单");
    await click(button(dialog, "复制磁力链接"));
    await waitForText(dialog, "已复制磁力链接");
    expect(copy).toHaveBeenCalledWith(samples.detail.magnetUri);
  } finally {
    if (original) Object.defineProperty(navigator, "clipboard", original);
    else Reflect.deleteProperty(navigator, "clipboard");
  }
});
