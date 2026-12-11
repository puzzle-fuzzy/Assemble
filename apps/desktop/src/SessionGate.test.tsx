import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import { act } from "react";
import { App } from "@/App";
import { BridgeError } from "@/lib/bridge";
import type { LocalSitesBridge } from "@/lib/local-sites";
import {
  button,
  cleanup,
  click,
  press,
  render,
  settle,
  text,
} from "@/test-support/dom";
import { FakeBridge, snapshot } from "@/test-support/fakes";
import { renderApp } from "@/test-support/render-app";

beforeEach(() => document.body.replaceChildren());
afterEach(cleanup);

function dialog() {
  const current = document.body.querySelector<HTMLElement>('[role="dialog"]');
  if (!current) throw new Error("缺少登录拦截弹窗");
  return current;
}

describe("登录拦截", () => {
  test("未登录时不能进入业务界面，Esc 无法绕过，登录成功后才放行", async () => {
    const source = new FakeBridge(snapshot());
    const view = await renderApp(source);
    expect(text(dialog())).toContain("需要登录");
    expect(view.host.querySelector("nav")).toBeNull();
    expect(view.host.querySelector('[id^="view-"]')).toBeNull();
    await act(async () =>
      document.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
      ),
    );
    expect(dialog()).toBeDefined();
    await act(async () => source.push(snapshot({ phase: "signedIn" })));
    expect(document.body.querySelector('[role="dialog"]')).toBeNull();
    expect(button(view.host, "文件传输")).toBeDefined();
    await act(async () => source.push(snapshot()));
    expect(text(dialog())).toContain("需要登录");
    expect(view.host.querySelector("nav")).toBeNull();
  });

  test("登录状态尚未读取时不加载页面，也不允许发起重复登录", async () => {
    const source = new FakeBridge(snapshot({ phase: "signedIn" }));
    let finish: ((value: ReturnType<typeof snapshot>) => void) | undefined;
    source.snapshot = () =>
      new Promise((resolve) => {
        finish = resolve;
      });
    const view = await renderApp(source);
    expect(view.host.querySelector("nav")).toBeNull();
    expect(button(dialog(), "使用浏览器登录")?.disabled).toBe(true);
    await act(async () => finish?.(source.current));
    await settle();
    expect(document.body.querySelector('[role="dialog"]')).toBeNull();
    expect(button(view.host, "文件传输")).toBeDefined();
  });

  test("登录请求未结束时仍可取消，取消后继续拦截", async () => {
    const source = new FakeBridge(snapshot());
    let finish: (() => void) | undefined;
    source.signIn = () => {
      source.calls.push("signIn");
      source.push(snapshot({ phase: "signingIn" }));
      return new Promise((resolve) => {
        finish = () => resolve(source.current);
      });
    };
    source.cancelSignIn = async () => {
      source.calls.push("cancelSignIn");
      source.push(snapshot());
      finish?.();
    };
    const view = await renderApp(source);
    await press(button(dialog(), "使用浏览器登录"));
    await settle();
    expect(text(dialog())).toContain("正在等待系统浏览器完成登录。");
    expect(button(dialog(), "取消登录")?.disabled).toBe(false);
    await click(button(dialog(), "取消登录"));
    expect(source.calls).toEqual(["signIn", "cancelSignIn"]);
    expect(text(dialog())).toContain("需要登录");
    expect(view.host.querySelector("nav")).toBeNull();
  });

  test("未登录的文件夹入口不启动业务页面，成功登录后保留目标页面", async () => {
    let focus: (() => void) | undefined;
    let reads = 0;
    const sites: LocalSitesBridge = {
      list: async () => {
        reads++;
        return [];
      },
      chooseAndStart: async () => null,
      stop: async () => {},
      open: async () => {},
      copy: async () => {},
      subscribe: async () => () => {},
      subscribeFocus: async (listener) => {
        focus = listener;
        return () => {};
      },
    };
    const source = new FakeBridge(snapshot());
    const view = await render(<App bridge={source} localSitesBridge={sites} />);
    await settle();
    await act(async () => focus?.());
    expect(reads).toBe(0);
    expect(view.host.querySelector("#view-localSites")).toBeNull();
    await act(async () => source.push(snapshot({ phase: "signedIn" })));
    await settle();
    expect(reads).toBeGreaterThan(0);
    expect(view.host.querySelector("#view-localSites")).not.toBeNull();
  });

  test("登录失败提示固定文案，超时原因只显示一份并允许重试", async () => {
    const source = new FakeBridge(snapshot());
    source.failWith = new BridgeError("UNREACHABLE", "secret internal host");
    await renderApp(source);
    await click(button(dialog(), "使用浏览器登录"));
    expect(document.body.textContent).toContain(
      "暂时连不上服务，请检查网络后重试。",
    );
    expect(document.body.textContent).not.toContain("secret internal host");
    source.failWith = null;
    source.signIn = async () => {
      source.push(
        snapshot({
          notice: { kind: "error", message: "等待浏览器登录超时，请重试。" },
        }),
      );
      throw new BridgeError("LOGIN_CALLBACK_FAILED", "internal timeout");
    };
    await click(button(dialog(), "使用浏览器登录"));
    const timeoutToasts = [
      ...document.body.querySelectorAll("[data-sonner-toast]"),
    ].filter((item) =>
      item.textContent?.includes("等待浏览器登录超时，请重试。"),
    );
    expect(timeoutToasts).toHaveLength(1);
    expect(timeoutToasts[0]?.textContent).not.toContain("操作没有完成");
    expect(button(dialog(), "使用浏览器登录")?.disabled).toBe(false);
  });
});
