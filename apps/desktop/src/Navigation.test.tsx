// 验证文字导航、账户中心与托盘入口，防止更换布局后丢失原有操作。
import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import { act } from "react";
import { App } from "@/App";
import { BridgeError } from "@/lib/bridge";
import type { LocalSitesBridge } from "@/lib/local-sites";
import {
  button,
  card,
  cleanup,
  click,
  dialog,
  field,
  fill,
  render,
  settle,
  text,
} from "@/test-support/dom";
import {
  ACCOUNT,
  DEVICE,
  FakeBridge,
  PLANNER,
  snapshot,
} from "@/test-support/fakes";
import {
  navigateAccount,
  openAccountMenu,
  renderApp,
} from "@/test-support/render-app";
import localSitesSamples from "../contract/local-sites.json";

beforeEach(() => document.body.replaceChildren());
afterEach(cleanup);

describe("主窗口导航", () => {
  test("登录后可管理本机静态服务，文件夹右键请求定位到服务和端口名单", async () => {
    let focus: (() => void) | undefined;
    const sites: LocalSitesBridge = {
      list: async () => localSitesSamples.sites,
      chooseAndStart: async () => null,
      stop: async () => {},
      open: async () => {},
      copy: async () => {},
      subscribe: async () => () => {},
      subscribeFocus: async (listener) => {
        focus = listener;
        return () => {
          focus = undefined;
        };
      },
    };
    const source = new FakeBridge(snapshot({ phase: "signedIn" }));
    const view = await render(<App bridge={source} localSitesBridge={sites} />);
    await settle();
    await act(async () => focus?.());
    await settle();
    expect(view.host.querySelector("#view-localSites")).not.toBeNull();
    expect(view.host.textContent).toContain("43121");
    expect(view.host.textContent).toContain("43122");
    expect(
      view.host.querySelector("#view-localSites")?.textContent,
    ).not.toContain("系统浏览器登录");
  });

  test("顶栏最右侧可以切换置顶，失败时保留原状态", async () => {
    const source = new FakeBridge(snapshot({ phase: "signedIn" }));
    const view = await render(<App overlayTitlebar bridge={source} />);
    await settle();
    const pin = button(view.host, "窗口置顶");
    expect(pin?.parentElement?.lastElementChild).toBe(pin ?? null);
    expect(pin?.closest("[data-tauri-drag-region]")).toBeNull();
    expect(pin?.getAttribute("aria-pressed")).toBe("false");

    await click(pin);
    expect(pin?.getAttribute("aria-pressed")).toBe("true");
    expect(pin?.title).toBe("取消置顶");
    expect(pin?.dataset.variant).toBe("default");

    source.failWith = new BridgeError("WINDOW_UNAVAILABLE", "fixture");
    await click(pin);
    expect(pin?.getAttribute("aria-pressed")).toBe("true");
    expect(pin?.disabled).toBe(false);

    source.failWith = null;
    await click(pin);
    expect(pin?.getAttribute("aria-pressed")).toBe("false");
    expect(
      source.calls.filter((call) => call.startsWith("mainWindowAlwaysOnTop:")),
    ).toEqual([
      "mainWindowAlwaysOnTop:true",
      "mainWindowAlwaysOnTop:false",
      "mainWindowAlwaysOnTop:false",
    ]);
  });

  test("macOS 顶栏的拖动区域避开导航链接和通知", async () => {
    const view = await render(
      <App
        overlayTitlebar
        bridge={new FakeBridge(snapshot({ phase: "signedIn" }))}
      />,
    );
    await settle();
    expect(button(view.host, "最小化")).toBeUndefined();
    expect(button(view.host, "最大化")).toBeUndefined();
    expect(button(view.host, "关闭窗口")).toBeUndefined();
    const regions = view.host.querySelectorAll("[data-tauri-drag-region]");
    expect(regions).toHaveLength(2);
    expect(regions[0]?.nextElementSibling?.getAttribute("data-slot")).toBe(
      "sidebar-content",
    );
    expect(regions[1]?.parentElement?.tagName).toBe("HEADER");
    expect(
      view.host.querySelector("header a")?.closest("[data-tauri-drag-region]"),
    ).toBeNull();
    expect(
      view.host
        .querySelector("header button")
        ?.closest("[data-tauri-drag-region]"),
    ).toBeNull();
    await click(button(view.host, "云盘"));
    expect(
      view.host.querySelector('header [data-slot="breadcrumb-page"]')
        ?.textContent,
    ).toBe("云盘");
  });

  test("Windows 窗口按钮紧接置顶，操作与拖动区域相互独立", async () => {
    const source = new FakeBridge(snapshot({ phase: "signedIn" }));
    const view = await render(<App windowsTitlebar bridge={source} />);
    await settle();
    const pin = button(view.host, "窗口置顶");
    const minimize = button(view.host, "最小化");
    const maximize = button(view.host, "最大化");
    const close = button(view.host, "关闭窗口");
    expect(pin?.nextElementSibling).toBe(minimize ?? null);
    expect(minimize?.nextElementSibling).toBe(maximize ?? null);
    expect(maximize?.nextElementSibling).toBe(close ?? null);
    expect(close?.parentElement?.lastElementChild).toBe(close ?? null);
    expect(view.host.querySelectorAll("[data-tauri-drag-region]")).toHaveLength(
      2,
    );
    expect(view.host.querySelector("header")?.className).not.toContain("pl-24");
    for (const control of [pin, minimize, maximize, close]) {
      expect(control).toBeDefined();
      expect(control?.closest("[data-tauri-drag-region]")).toBeNull();
    }

    await click(maximize);
    expect(button(view.host, "还原窗口")).toBe(maximize);
    await click(maximize);
    expect(button(view.host, "最大化")).toBe(maximize);
    await act(async () => source.pushMainWindowMaximized(true));
    expect(button(view.host, "还原窗口")).toBe(maximize);
    await click(minimize);
    await click(close);
    expect(source.calls).toEqual([
      "mainWindowToggleMaximize",
      "mainWindowToggleMaximize",
      "mainWindowMinimize",
      "mainWindowClose",
    ]);

    source.failWith = new BridgeError("WINDOW_UNAVAILABLE", "fixture");
    await click(maximize);
    expect(button(view.host, "还原窗口")).toBe(maximize);
    expect(maximize?.disabled).toBe(false);
  });

  test("迟到的窗口缩放查询不覆盖系统快捷键的新状态", async () => {
    const source = new FakeBridge(snapshot({ phase: "signedIn" }));
    let resolve: ((value: boolean) => void) | undefined;
    source.mainWindowIsMaximized = () =>
      new Promise<boolean>((done) => {
        resolve = done;
      });
    const view = await render(<App windowsTitlebar bridge={source} />);
    await settle();
    expect(resolve).toBeDefined();
    await act(async () => {
      source.pushMainWindowMaximized(true);
      resolve?.(false);
    });
    expect(button(view.host, "还原窗口")).toBeDefined();
    expect(button(view.host, "最大化")).toBeUndefined();
  });

  test("默认显示传输，菜单展示文字与唯一选中项，点击后切换整页内容", async () => {
    const view = await renderApp(
      new FakeBridge(snapshot({ phase: "signedIn" })),
    );
    const current = () => view.host.querySelector('[aria-current="page"]');
    expect(view.host.querySelector("[data-tauri-drag-region]")).toBeNull();
    expect(current()?.getAttribute("aria-label")).toBe("文件传输");
    expect(text(view.host)).not.toContain("季度报表.xlsx");
    expect(view.host.querySelector('[data-slot="popover-content"]')).toBeNull();
    for (const name of ["文件传输", "云盘", "日程", "通讯录"]) {
      const trigger = button(view.host, name);
      expect(trigger?.querySelector("span")?.textContent).toBe(name);
      await click(trigger);
      expect(current()).toBe(trigger ?? null);
      expect(
        view.host.querySelectorAll(
          'nav[aria-label="主功能"] [aria-current="page"]',
        ),
      ).toHaveLength(1);
      expect(
        view.host
          .querySelector("section[id^=view-]:not([hidden])")
          ?.getAttribute("aria-label"),
      ).toBe(name);
    }
    await click(button(view.host, "云盘"));
    expect(text(view.host)).toContain("季度报表.xlsx");
    expect(text(view.host)).not.toContain("还没有收发过文件。");
  });

  test("侧栏底部显示当前身份，账户菜单进入账户中心并将焦点交给页面", async () => {
    const view = await renderApp(
      new FakeBridge(snapshot({ phase: "signedIn" })),
      "云盘",
    );
    expect(text(view.host)).not.toContain("这台设备");
    expect(button(view.host, "退出登录")).toBeUndefined();
    const trigger = button(view.host, "账户菜单");
    expect(trigger?.closest('[data-slot="sidebar-footer"]')).not.toBeNull();
    expect(trigger?.textContent).toContain(ACCOUNT.displayName);
    expect(
      button(
        view.host.querySelector('nav[aria-label="主功能"]') as HTMLElement,
        "账户中心",
      ),
    ).toBeUndefined();
    await navigateAccount(view.host);
    expect(text(card(view.host, "账户"))).toContain("这台设备：MacBook-Pro");
    expect(card(view.host, "设备")).toBeDefined();
    expect(document.activeElement).toBe(
      view.host.querySelector('header [data-slot="breadcrumb-page"]'),
    );
    expect(document.body.querySelector('[role="menu"]')).toBeNull();
    expect(
      view.host.querySelector('[data-slot="popover-content"]') === null,
    ).toBe(true);
    await click(button(view.host, "云盘"));
    expect(button(view.host, "退出登录")).toBeUndefined();
    expect(
      view.host
        .querySelector('nav [aria-current="page"]')
        ?.getAttribute("aria-label"),
    ).toBe("云盘");
  });

  test("账户菜单关闭回到触发器；退出失败保留身份与草稿，进行中只发一次命令", async () => {
    const source = new FakeBridge(snapshot({ phase: "signedIn" }));
    let reject: ((error: unknown) => void) | undefined;
    source.signOut = async () => {
      source.calls.push("signOut");
      return new Promise<typeof source.current>((_, fail) => {
        reject = fail;
      });
    };
    const view = await renderApp(source, "日程");
    await click(button(card(view.host, "日程"), "新建日程"));
    await fill(dialog("新建日程"), "标题", "退出失败仍需保留");
    await click(button(dialog("新建日程"), "关闭"));
    const trigger = await openAccountMenu(view.host);
    await act(async () => {
      document.activeElement?.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
      );
    });
    await settle();
    expect(document.activeElement).toBe(trigger ?? null);
    await openAccountMenu(view.host);
    const item = [
      ...document.body.querySelectorAll<HTMLElement>('[role="menuitem"]'),
    ].find((candidate) => candidate.textContent === "退出登录");
    await click(item);
    // 退出期间仍可打开外观菜单，但不能重复发起账户操作。
    expect(trigger.disabled).toBe(false);
    await openAccountMenu(view.host);
    const pendingLogout = [
      ...document.body.querySelectorAll<HTMLElement>('[role="menuitem"]'),
    ].find((candidate) => candidate.textContent === "退出登录");
    expect(pendingLogout?.getAttribute("aria-disabled")).toBe("true");
    await click(pendingLogout);
    expect(source.calls.filter((call) => call === "signOut")).toHaveLength(1);
    await act(async () =>
      document.activeElement?.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
      ),
    );
    await act(async () => reject?.({ code: "SERVICE_UNAVAILABLE" }));
    await settle();
    expect(trigger.disabled).toBe(false);
    expect(trigger.textContent).toContain(ACCOUNT.displayName);
    await click(button(view.host, "继续编辑"));
    expect(field(dialog("新建日程"), "标题").value).toBe("退出失败仍需保留");
    expect(
      view.host.querySelector('[data-sonner-toast][data-type="error"]'),
    ).not.toBeNull();
  });

  test("日程弹窗暂时关闭并切换页面后仍保留草稿，取消后清空", async () => {
    const view = await renderApp(
      new FakeBridge(snapshot({ phase: "signedIn" })),
      "日程",
    );
    const trigger = button(card(view.host, "日程"), "新建日程");
    if (!trigger) throw new Error("new schedule action missing");
    await click(trigger);
    await fill(dialog("新建日程"), "标题", "周五带上合同");
    await fill(dialog("新建日程"), "备注", "先给同事确认");
    await act(async () => {
      document.activeElement?.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
      );
    });
    await settle();
    expect(document.activeElement).toBe(trigger ?? null);
    await click(button(view.host, "云盘"));
    expect(button(view.host, "保存")).toBeUndefined();
    await click(button(view.host, "日程"));
    await click(button(view.host, "继续编辑"));
    expect(field(dialog("新建日程"), "标题").value).toBe("周五带上合同");
    expect(field(dialog("新建日程"), "备注").value).toBe("先给同事确认");
    await click(button(dialog("新建日程"), "取消"));
    await click(button(card(view.host, "日程"), "新建日程"));
    expect(field(dialog("新建日程"), "标题").value).toBe("");
  });

  test.each([false, true])(
    "账户更替后不显示上一账户的日程草稿（经过退出：%s）",
    async (signedOut) => {
      const source = new FakeBridge(snapshot({ phase: "signedIn" }));
      const view = await renderApp(source, "日程");
      await click(button(card(view.host, "日程"), "新建日程"));
      await fill(dialog("新建日程"), "标题", "原账户的私人草稿");
      if (signedOut) await act(async () => source.push(snapshot()));
      await act(async () =>
        source.push({
          ...snapshot({ phase: "signedIn" }),
          session: {
            phase: "signedIn",
            account: { ...ACCOUNT, id: "account-2" },
            device: { ...DEVICE, id: "device-2" },
          },
        }),
      );
      expect(button(view.host, "保存") === undefined).toBe(true);
      await click(button(card(view.host, "日程"), "新建日程"));
      expect(field(dialog("新建日程"), "标题").value).toBe("");
    },
  );

  test("托盘和通知会切到日程，切走后同一个入口仍可再次定位", async () => {
    const source = new FakeBridge(snapshot({ phase: "signedIn" }));
    const view = await renderApp(source, "云盘");
    await act(async () =>
      source.push({
        ...source.current,
        planner: { ...PLANNER, compose: "reminder" },
      }),
    );
    expect(button(view.host, "保存")).toBeDefined();
    expect(
      view.host
        .querySelector('[aria-current="page"]')
        ?.getAttribute("aria-label"),
    ).toBe("日程");
    await click(button(view.host, "文件传输"));
    expect(source.calls).toContain("plannerCompose:null");
    // Rust 确认清理后，再收到相同的托盘事件。
    await act(async () =>
      source.push({ ...source.current, planner: { ...PLANNER } }),
    );
    await act(async () =>
      source.push({
        ...source.current,
        planner: { ...PLANNER, compose: "reminder" },
      }),
    );
    expect(button(view.host, "保存")).toBeDefined();
    await act(async () =>
      source.push({
        ...source.current,
        planner: { ...PLANNER, focus: "reminder-1" },
      }),
    );
    await click(button(view.host, "云盘"));
    expect(source.calls).toContain("plannerFocus:null");
    await act(async () =>
      source.push({ ...source.current, planner: { ...PLANNER } }),
    );
    await act(async () =>
      source.push({
        ...source.current,
        planner: { ...PLANNER, focus: "reminder-1" },
      }),
    );
    expect(
      view.host
        .querySelector('[aria-current="page"]')
        ?.getAttribute("aria-label"),
    ).toBe("日程");
  });

  test("浏览器完成登录后账户中心显示当前账户与设备", async () => {
    const source = new FakeBridge(snapshot({ phase: "signingIn" }));
    const view = await renderApp(source, "账户");
    expect(text(document.body)).toContain("完成后会自动进入");
    await act(async () => source.push(snapshot({ phase: "signedIn" })));
    await settle();
    await navigateAccount(view.host);
    expect(button(view.host, "退出登录")).toBeDefined();
    expect(text(view.host)).toContain("这台设备：MacBook-Pro");
  });
});
