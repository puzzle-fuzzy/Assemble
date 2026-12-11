import { afterEach, beforeEach, expect, mock, test } from "bun:test";
import { setLanguage } from "@assemble/display";
import { act } from "react";
import { App } from "./App";
import type { AdminSession } from "./lib/api";
import { decodeVersions, type Site, type SiteVersion } from "./lib/sites-api";
import {
  adminLocation,
  button,
  cleanup,
  click,
  render,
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
const initialSite: Site = {
  id: "site-one",
  slug: "demo",
  revision: 1,
  liveVersionId: null,
  liveUrl: null,
};
const release = (id: string, spa = false): SiteVersion => ({
  id,
  createdAt: "2026-11-30T03:00:00.000Z",
  size: 1200,
  fileCount: 3,
  spa,
  previewUrl: `http://127.0.0.1:8788/preview/${id}/`,
  wasPublished: false,
});
const savedFetch = globalThis.fetch;
let restoreLocation: () => void;
let sites: Site[];
let versions: SiteVersion[];
let calls: { path: string; init: RequestInit | undefined }[];
let configured: boolean;
let rejectWrite: Response | null;
let writeDelay: Promise<void> | null;

function json(value: unknown, status = 200) {
  return Response.json(value, { status });
}

function writes() {
  return calls.filter(({ init }) => init?.method !== "GET");
}

beforeEach(() => {
  restoreLocation = adminLocation("/admin/#sites");
  setLanguage("zh-CN");
  sites = [];
  versions = [];
  calls = [];
  configured = true;
  rejectWrite = null;
  writeDelay = null;
  async function respond(input: RequestInfo | URL, init?: RequestInit) {
    const path = String(input);
    const method = init?.method ?? "GET";
    calls.push({ path, init });
    if (path === "/v1/admin/session") return Promise.resolve(json(session));
    if (path === "/v1/admin/notifications")
      return Promise.resolve(json({ available: true, items: [] }));
    if (method !== "GET") {
      if (writeDelay) await writeDelay;
      if (rejectWrite) return rejectWrite;
    }
    if (path === "/v1/admin/sites" && method === "GET")
      return Promise.resolve(json({ configured, sites }));
    if (path === "/v1/admin/sites" && method === "POST") {
      sites = [{ ...initialSite }];
      return Promise.resolve(json(sites[0], 201));
    }
    if (path.endsWith("/versions") && method === "GET")
      return Promise.resolve(json({ versions }));
    if (path.includes("/versions?spa=") && method === "POST") {
      const version = {
        ...release("version-one", path.endsWith("=true")),
        inspection: {
          rootRelative: 2,
          missing: 1,
          serviceWorker: true,
          skipped: true,
        },
      };
      versions = [version, ...versions];
      return Promise.resolve(json(version, 201));
    }
    if (path.endsWith("/publication")) {
      const { versionId = null, revision } = JSON.parse(String(init?.body));
      if (sites[0]?.revision !== revision) {
        return Promise.resolve(
          json(
            {
              error: {
                code: "VERSION_CONFLICT",
                message: "private filesystem diagnosis",
              },
            },
            409,
          ),
        );
      }
      versions = versions.map((version) =>
        version.id === versionId ? { ...version, wasPublished: true } : version,
      );
      sites = [
        {
          ...initialSite,
          revision: revision + 1,
          liveVersionId: versionId,
          liveUrl: versionId ? "http://127.0.0.1:8788/sites/demo/" : null,
        },
      ];
      return Promise.resolve(json(sites[0]));
    }
    if (path.endsWith("/versions/version-two") && method === "DELETE") {
      versions = versions.filter((version) => version.id !== "version-two");
      return Promise.resolve(new Response(null, { status: 204 }));
    }
    return Promise.resolve(json({}, 404));
  }
  globalThis.fetch = mock(respond) as unknown as typeof fetch;
});

afterEach(async () => {
  await cleanup();
  globalThis.fetch = savedFetch;
  restoreLocation();
  await act(async () => setLanguage("zh-CN"));
});

function dialog(role: "dialog" | "alertdialog" = "dialog") {
  const found = document.body.querySelector<HTMLElement>(`[role="${role}"]`);
  if (!found) throw new Error(`Missing ${role}`);
  return found;
}

function versionRow(id: string) {
  const code = [...dialog().querySelectorAll("code")].find(
    (item) => item.title === id,
  );
  const row = code?.closest("tr");
  if (!row) throw new Error(`Missing version ${id}`);
  return row;
}

async function text(input: HTMLInputElement, value: string) {
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )?.set?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function chooseZip(file: File) {
  const input = dialog().querySelector<HTMLInputElement>('input[type="file"]');
  if (!input) throw new Error("Missing ZIP chooser");
  await act(async () => {
    Object.defineProperty(input, "files", {
      value: { length: 1, item: () => file },
    });
    input.dispatchEvent(new Event("change", { bubbles: true }));
  });
}

async function openHistory() {
  const host = await render(<App />);
  await waitForText(host, "demo");
  await click(button(host, "管理 demo 的版本"));
  await waitFor(
    () => dialog().querySelector('input[type="file"]') !== null,
    "version history",
  );
  return host;
}

test("新站点上传 ZIP 后只生成预览，明确确认后才切换正式地址", async () => {
  const host = await render(<App />);
  await waitForText(host, "暂无站点");
  await click(button(host, "新建站点"));
  const slug = dialog().querySelector<HTMLInputElement>("input[required]");
  if (!slug) throw new Error("Missing slug");
  await text(slug, "Demo");
  await click(button(dialog(), "创建站点"));
  await waitForText(document.body, "暂无版本");
  const file = new File(["fixture archive"], "demo.zip", {
    type: "application/zip",
  });
  await chooseZip(file);
  const checkbox = dialog().querySelector<HTMLElement>('[role="checkbox"]');
  if (!checkbox) throw new Error("Missing SPA option");
  await click(checkbox);
  const uploadButton = button(dialog(), "上传并检查");
  expect(uploadButton.disabled).toBeFalse();
  await act(async () => {
    uploadButton.form?.dispatchEvent(
      new Event("submit", { bubbles: true, cancelable: true }),
    );
  });
  await waitForText(document.body, "版本可预览，等待发布。");
  const receipt = [...dialog().querySelectorAll('[role="status"]')].find(
    (status) => status.textContent?.includes("版本可预览，等待发布。"),
  );
  expect(receipt?.textContent).toContain("有 2 处引用从域名根路径加载");
  const warnings = versionRow("version-one").querySelector(
    '[aria-label="资源检查提醒"]',
  );
  expect(warnings?.textContent).toContain("压缩包内找不到 1 处引用的资源");
  expect(warnings?.textContent).toContain("发现可能的 Service Worker 注册");
  expect(warnings?.textContent).toContain("部分资源未检查");
  expect(writes().map(({ path }) => path)).toEqual([
    "/v1/admin/sites",
    "/v1/admin/sites/site-one/versions?spa=true",
  ]);
  const upload = writes()[1]?.init;
  const headers = new Headers(upload?.headers);
  expect(upload?.body).toBe(file);
  expect(upload?.credentials).toBe("same-origin");
  expect(upload?.redirect).toBe("error");
  expect(headers.get("content-type")).toBe("application/zip");
  expect(headers.get("x-csrf-token")).toBe(session.csrfToken);
  const preview =
    versionRow("version-one").querySelector<HTMLAnchorElement>("a");
  expect(preview?.href).toBe(release("version-one").previewUrl);
  expect(preview?.target).toBe("_blank");
  expect(preview?.rel).toBe("noopener noreferrer");
  expect(dialog().textContent).not.toContain("打开正式站点");
  await click(button(versionRow("version-one"), "发布"));
  await click(button(dialog("alertdialog"), "取消"));
  expect(writes()).toHaveLength(2);
  await click(button(versionRow("version-one"), "发布"));
  await click(button(dialog("alertdialog"), "发布"));
  await waitForText(dialog(), "正式版本已更新。");
  const requested = writes().at(-1);
  expect(requested?.path).toBe("/v1/admin/sites/site-one/publication");
  expect(requested?.init?.method).toBe("PUT");
  expect(JSON.parse(String(requested?.init?.body))).toEqual({
    versionId: "version-one",
    revision: 1,
  });
  expect(versionRow("version-one").textContent).toContain("已发布");
  expect(dialog().textContent).toContain("打开正式站点");
  expect(versionRow("version-one").textContent).not.toContain("删除版本");
});

test("创建和上传等待服务端回执，期间保留弹窗与上传状态", async () => {
  const creation = Promise.withResolvers<void>();
  writeDelay = creation.promise;
  const host = await render(<App />);
  await waitForText(host, "暂无站点");
  await click(button(host, "新建站点"));
  const slug = dialog().querySelector<HTMLInputElement>("input[required]");
  if (!slug) throw new Error("Missing slug");
  await text(slug, "demo");
  await click(button(dialog(), "创建站点"));
  expect(button(dialog(), "取消").disabled).toBeTrue();
  expect(dialog().querySelector('[data-slot="dialog-close"]')).toBeNull();
  await act(async () => {
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
  });
  expect(dialog().textContent).toContain("正在创建");
  expect(writes()[0]?.init?.signal?.aborted).toBeFalse();
  await act(async () => creation.resolve());
  await waitForText(document.body, "暂无版本");

  const upload = Promise.withResolvers<void>();
  writeDelay = upload.promise;
  await chooseZip(new File(["fixture archive"], "demo.zip"));
  await act(async () => {
    button(dialog(), "上传并检查").form?.dispatchEvent(
      new Event("submit", { bubbles: true, cancelable: true }),
    );
  });
  expect(button(dialog(), "重新读取").disabled).toBeTrue();
  expect(dialog().querySelector('[data-slot="dialog-close"]')).toBeNull();
  await act(async () => {
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
  });
  expect(dialog().textContent).toContain("正在上传和检查 ZIP");
  expect(writes()[1]?.init?.signal?.aborted).toBeFalse();
  await act(async () => upload.resolve());
  await waitForText(dialog(), "版本可预览，等待发布。");
  expect(button(dialog(), "重新读取").disabled).toBeFalse();
  expect(dialog().querySelector('[data-slot="dialog-close"]')).not.toBeNull();
});

test("从版本记录重新读取时同步外部发布状态和最新修订", async () => {
  sites = [{ ...initialSite }];
  versions = [release("version-one")];
  await openHistory();
  expect(versionRow("version-one").textContent).toContain("未发布");
  sites = [
    {
      ...initialSite,
      revision: 9,
      liveVersionId: "version-one",
      liveUrl: "http://127.0.0.1:8788/sites/demo/",
    },
  ];
  versions = [{ ...release("version-one"), wasPublished: true }];
  await click(button(dialog(), "重新读取"));
  await waitForText(document.body, "下线站点");
  expect(versionRow("version-one").textContent).toContain("已发布");
  expect(versionRow("version-one").textContent).not.toContain("删除版本");
  await click(button(dialog(), "下线站点"));
  await click(button(dialog("alertdialog"), "下线站点"));
  expect(JSON.parse(String(writes()[0]?.init?.body))).toEqual({ revision: 9 });
});

test("回滚、下线和删除均要求确认，按返回结果更新正式指针", async () => {
  sites = [
    {
      ...initialSite,
      liveVersionId: "version-two",
      liveUrl: "http://127.0.0.1:8788/sites/demo/",
      revision: 7,
    },
  ];
  versions = [
    {
      ...release("version-two"),
      inspection: {
        rootRelative: 0,
        missing: 0,
        serviceWorker: false,
        skipped: false,
      },
    },
    { ...release("version-one"), wasPublished: true },
  ];
  await openHistory();
  expect(
    versionRow("version-two").querySelector('[aria-label="资源检查提醒"]'),
  ).toBeNull();
  await click(button(versionRow("version-one"), "回滚"));
  await click(button(dialog("alertdialog"), "回滚"));
  expect(JSON.parse(String(writes()[0]?.init?.body))).toEqual({
    versionId: "version-one",
    revision: 7,
  });
  expect(versionRow("version-one").textContent).toContain("已发布");
  await click(button(versionRow("version-two"), "删除版本"));
  await click(button(dialog("alertdialog"), "删除版本"));
  await waitForText(dialog(), "版本已删除。");
  expect(writes()[1]?.path).toBe(
    "/v1/admin/sites/site-one/versions/version-two",
  );
  expect(writes()[1]?.init?.method).toBe("DELETE");
  expect(dialog().querySelector('code[title="version-two"]')).toBeNull();
  await click(button(dialog(), "下线站点"));
  await click(button(dialog("alertdialog"), "下线站点"));
  expect(writes()[2]?.init?.method).toBe("DELETE");
  expect(JSON.parse(String(writes()[2]?.init?.body))).toEqual({ revision: 8 });
  expect(dialog().textContent).toContain("站点已下线。");
  expect(dialog().textContent).not.toContain("打开正式站点");
});

test("过期版本需要重新读取，外部链接隔离，错误不显示服务端诊断", async () => {
  sites = [{ ...initialSite }];
  versions = [
    release("version-one"),
    { ...release("version-two"), previewUrl: "http://localhost/admin/" },
    { ...release("version-three"), previewUrl: "javascript:alert(1)" },
  ];
  await openHistory();
  expect(versionRow("version-two").querySelector("a")).toBeNull();
  expect(versionRow("version-three").querySelector("a")).toBeNull();
  sites = [{ ...initialSite, revision: 5 }];
  await click(button(versionRow("version-one"), "发布"));
  await click(button(dialog("alertdialog"), "发布"));
  await waitFor(
    () => errorToastText().includes("站点已被更新，请重新读取后再操作。"),
    "站点错误 toast",
  );
  expect(dialog("alertdialog").textContent).not.toContain(
    "private filesystem diagnosis",
  );
  await click(button(dialog("alertdialog"), "重新读取"));
  await waitFor(
    () => document.body.querySelector('code[title="version-one"]') !== null,
    "reloaded history",
  );
  expect(writes()).toHaveLength(1);
  await click(button(versionRow("version-one"), "发布"));
  await click(button(dialog("alertdialog"), "发布"));
  expect(JSON.parse(String(writes()[1]?.init?.body))).toEqual({
    versionId: "version-one",
    revision: 5,
  });
});

test("站点访问源未配置时禁用创建，支持英文文案", async () => {
  configured = false;
  const host = await render(<App />);
  await waitForText(host, "尚未配置独立的站点访问地址");
  expect(button(host, "新建站点").disabled).toBeTrue();
  await act(async () => setLanguage("en"));
  await settle();
  expect(host.textContent).toContain(
    "A separate site address must be configured",
  );
  expect(button(host, "New site").disabled).toBeTrue();
  expect(writes()).toHaveLength(0);
});

test("检查结果允许旧版本缺省，拒绝负数或非法字段", () => {
  const version = release("version-one");
  expect(decodeVersions({ versions: [version] }).versions).toEqual([version]);
  expect(() =>
    decodeVersions({
      versions: [
        {
          ...version,
          inspection: {
            rootRelative: -1,
            missing: 0,
            serviceWorker: false,
            skipped: true,
          },
        },
      ],
    }),
  ).toThrow("ADMIN_REQUEST_FAILED");
  expect(() =>
    decodeVersions({
      versions: [
        {
          ...version,
          inspection: {
            rootRelative: 1,
            missing: 1,
            serviceWorker: 0,
            skipped: true,
          },
        },
      ],
    }),
  ).toThrow("ADMIN_REQUEST_FAILED");
});

import { errorToastText } from "./test-support/dom";
