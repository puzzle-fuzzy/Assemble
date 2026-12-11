// 界面测试：注入替身桥接，在真实 DOM 里验证用户看到的与触发的操作。

import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import { act } from "react";
import { toast } from "sonner";
import { BridgeError } from "@/lib/bridge";
import type { TransferView } from "@/lib/types";
import {
  button,
  buttons,
  card,
  cleanup,
  click,
  launchSwitch,
  press,
  settle,
  text,
  textField,
  typeInto,
} from "@/test-support/dom";
import {
  ACCOUNT,
  DEVICE,
  DRIVE,
  FakeBridge,
  OTHER,
  service,
  signedIn,
  snapshot,
  transfer,
  UPDATE,
} from "@/test-support/fakes";
import {
  navigateSettings,
  openAccountMenu,
  renderApp,
} from "@/test-support/render-app";

beforeEach(() => {
  document.body.replaceChildren();
});

afterEach(async () => {
  toast.dismiss();
  await cleanup();
});

describe("版本信息", () => {
  test("顶栏显示版本，用户菜单的关于展示官网，侧栏功能区不重复入口", async () => {
    for (const current of [
      snapshot({ phase: "signedIn" }),
      snapshot({ phase: "signedIn", service: service({ reachable: false }) }),
    ]) {
      const view = await renderApp(new FakeBridge(current));
      expect(view.host.querySelector("header")?.textContent).toContain(
        "本地测试 - 0.1.0.1234567",
      );
      expect(view.host.querySelector("footer") === null).toBe(true);
      const nav = view.host.querySelector(
        'nav[aria-label="主功能"]',
      ) as HTMLElement;
      expect(button(nav, "关于软件")).toBeUndefined();
      expect(button(nav, "关于")).toBeUndefined();
      const trigger = await openAccountMenu(view.host);
      expect(trigger.closest('[data-slot="sidebar-footer"]')).not.toBeNull();
      const about = [
        ...document.body.querySelectorAll<HTMLElement>('[role="menuitem"]'),
      ].find((item) => item.textContent === "关于");
      await click(about);
      const aboutDialog =
        document.body.querySelector<HTMLElement>('[role="dialog"]');
      expect(aboutDialog?.textContent).toContain("本地测试 - 0.1.0.1234567");
      expect(aboutDialog?.textContent).toContain("http://127.0.0.1:8787");
      expect(aboutDialog?.textContent).toContain(
        "github.com/puzzle-fuzzy/Assemble",
      );
      expect(aboutDialog?.textContent).toContain("烟熏三文鱼");
      expect(aboutDialog?.textContent).toContain("开发人员");
      expect(aboutDialog?.textContent).toContain("技术栈");
      for (const technology of [
        "Rust",
        "Tauri 2",
        "React",
        "TypeScript",
        "SQLite",
        "Bun",
      ])
        expect(aboutDialog?.textContent).toContain(technology);
      expect(aboutDialog?.contains(document.activeElement)).toBe(true);
      expect(
        view.host.querySelector("section[id^=view-]:not([hidden])")?.id,
      ).toBe("view-transfers");
      expect(document.body.querySelector('[role="menu"]')).toBeNull();
      await act(async () => {
        document.activeElement?.dispatchEvent(
          new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
        );
      });
      await settle();
      expect(document.body.querySelector('[role="dialog"]')).toBeNull();
      expect(document.activeElement).toBe(trigger);
      await view.unmount();
    }
  });
});

describe("关于链接", () => {
  test("只向 Rust 传递固定目标，不传入网址", async () => {
    const source = new FakeBridge(snapshot({ phase: "signedIn" }));
    const view = await renderApp(source);
    await openAccountMenu(view.host);
    await click(
      [
        ...document.body.querySelectorAll<HTMLElement>('[role="menuitem"]'),
      ].find((item) => item.textContent === "关于"),
    );
    await click(button(document.body, "http://127.0.0.1:8787"));
    await click(button(document.body, "github.com/puzzle-fuzzy/Assemble"));
    const developer = [
      ...document.body.querySelectorAll<HTMLButtonElement>("button"),
    ].find(
      (item) =>
        item.textContent?.includes("puzzle-fuzzy") &&
        item.textContent?.includes("烟熏三文鱼"),
    );
    await click(developer);
    expect(source.calls).toEqual([
      "openAboutLink:service",
      "openAboutLink:repository",
      "openAboutLink:developer",
    ]);
  });
});

describe("连接状态", () => {
  test("探测期间提示检测，正常连接后不再显示含糊的服务类型", async () => {
    const source = new FakeBridge(
      snapshot({
        phase: "signedIn",
        service: service({ target: "development", reachable: null }),
      }),
    );
    const view = await renderApp(source);
    await settle();
    expect(text(view.host)).toContain("正在检测连接");

    await act(async () => {
      source.push(
        snapshot({
          phase: "signedIn",
          service: service({ target: "development", reachable: true }),
        }),
      );
    });
    expect(text(view.host)).not.toContain("本地开发服务");
    expect(text(view.host)).not.toContain("正式服务");
    expect(text(view.host)).not.toContain("正在检测连接");
    expect(text(view.host)).not.toContain("暂不可达");
  });

  test("服务不可达时如实说明", async () => {
    const source = new FakeBridge(
      snapshot({
        phase: "signedIn",
        service: service({ target: "production", reachable: false }),
      }),
    );
    const view = await renderApp(source);
    await settle();
    expect(text(view.host)).toContain("连接已断开，正在重连");
  });

  test("登录后只提示连接中和断线，正常连接不显示状态文字", async () => {
    const source = new FakeBridge(
      snapshot({
        phase: "signedIn",
        service: service({ stream: "connecting" }),
      }),
    );
    const view = await renderApp(source);
    await settle();
    // 事件流还在建立：不能说成"已连接"。
    expect(text(view.host)).toContain("正在连接…");

    await act(async () => {
      source.push(
        snapshot({
          phase: "signedIn",
          service: service({ stream: "connected" }),
        }),
      );
    });
    expect(text(view.host)).not.toContain("已连接");
    expect(text(view.host)).not.toContain("正在连接");

    await act(async () => {
      source.push(
        snapshot({
          phase: "signedIn",
          service: service({ stream: "reconnecting" }),
        }),
      );
    });
    expect(text(view.host)).toContain("连接已断开，正在重连");

    // 连服务都探不到：同一句话，不再说成服务名不可达。
    await act(async () => {
      source.push(
        snapshot({ phase: "signedIn", service: service({ reachable: false }) }),
      );
    });
    expect(text(view.host)).toContain("连接已断开，正在重连");
    expect(text(view.host)).not.toContain("正式服务暂不可达");
  });
});

describe("账户", () => {
  test("未登录时可以发起登录，进行中不重复触发", async () => {
    const source = new FakeBridge(snapshot());
    await renderApp(source, "账户");
    await settle();

    const signIn = button(document.body, "使用浏览器登录");
    if (!signIn) throw new Error("没有找到登录按钮");
    // 让登录命令一直挂着，断言完再放行：不靠零延时定时器和界面的重渲染赛跑。
    source.hold();
    await press(signIn);
    await settle();
    expect(source.calls).toEqual(["signIn"]);
    // 命令还没返回：不再显示可重复点击的按钮。
    expect(button(document.body, "使用浏览器登录")).toBeUndefined();
    source.release();
    await settle();
    expect(button(document.body, "使用浏览器登录")).toBeDefined();
    // 整个过程只触发了一次登录。
    expect(source.calls).toEqual(["signIn"]);
  });

  test("服务不可达时不能登录，并说明原因", async () => {
    const source = new FakeBridge(
      snapshot({
        service: service({ target: "production", reachable: false }),
      }),
    );
    await renderApp(source, "账户");
    await settle();

    expect(button(document.body, "使用浏览器登录")?.disabled).toBe(true);
    expect(text(document.body)).toContain("服务暂不可达，恢复后即可登录。");
    expect(source.calls).toEqual([]);
  });

  test("登录进行中可以取消", async () => {
    const source = new FakeBridge(snapshot({ phase: "signingIn" }));
    await renderApp(source, "账户");
    await settle();

    expect(text(document.body)).toContain("正在等待系统浏览器完成登录。");
    await click(button(document.body, "取消登录"));
    expect(source.calls).toEqual(["cancelSignIn"]);
  });

  test("已登录时显示账户并可以退出", async () => {
    const source = new FakeBridge(snapshot({ phase: "signedIn" }));
    const view = await renderApp(source, "账户");
    await settle();

    expect(text(view.host)).toContain("Example（example）");
    await click(button(view.host, "退出登录"));
    expect(source.calls).toEqual(["signOut"]);
  });

  test("显示名与用户名相同时不重复显示", async () => {
    const source = new FakeBridge(snapshot({ phase: "signedIn" }));
    source.current = {
      ...source.current,
      session: signedIn({ ...ACCOUNT, displayName: "example" }),
    };
    const view = await renderApp(source, "账户");
    await settle();
    expect(text(view.host)).toContain("example");
    expect(text(view.host)).not.toContain("（example）");
  });

  test("账户显示已验证邮箱与默认头像", async () => {
    const source = new FakeBridge(snapshot({ phase: "signedIn" }));
    source.current = {
      ...source.current,
      session: signedIn({ ...ACCOUNT, email: "user@example.test" }),
    };
    const view = await renderApp(source, "账户");
    await settle();
    expect(text(view.host)).toContain("Example（user@example.test）");
    expect(
      view.host.querySelector('#view-account [data-slot="avatar-fallback"]'),
    ).not.toBeNull();
  });

  test("已登录时显示这台设备在账户里的名字", async () => {
    const source = new FakeBridge(snapshot({ phase: "signedIn" }));
    const view = await renderApp(source, "账户");
    await settle();

    expect(text(view.host)).toContain("这台设备：MacBook-Pro");

    // 设备在别的设备上被改名后，随状态推送更新。
    await act(async () => {
      source.push({
        ...snapshot({ phase: "signedIn" }),
        session: {
          phase: "signedIn",
          account: ACCOUNT,
          device: { ...DEVICE, name: "家里的 Mac" },
        },
        devices: [{ ...DEVICE, name: "家里的 Mac" }],
      });
    });
    expect(text(view.host)).toContain("这台设备：家里的 Mac");
    expect(text(view.host)).not.toContain("这台设备：MacBook-Pro");
  });

  test("命令失败时显示固定文案，不回显技术细节", async () => {
    const source = new FakeBridge(snapshot({ phase: "signedIn" }));
    source.failWith = new BridgeError(
      "UNREACHABLE",
      "connect tcp 10.0.0.1:3300: refused",
    );
    const view = await renderApp(source, "账户");
    await settle();

    await click(button(view.host, "退出登录"));
    expect(text(view.host)).toContain("暂时连不上服务，请检查网络后重试。");
    expect(text(view.host)).not.toContain("10.0.0.1");
  });
});

describe("提示", () => {
  test("登录超时使用 toast，状态重复推送时不叠加", async () => {
    const source = new FakeBridge(
      snapshot({
        notice: { kind: "error", message: "等待浏览器登录超时，请重试。" },
      }),
    );
    await renderApp(source);
    expect(text(document.body)).toContain("等待浏览器登录超时，请重试。");
    expect(
      document.body.querySelectorAll('[data-sonner-toast][data-type="error"]'),
    ).toHaveLength(1);
    expect(
      document.body.querySelector('[role="dialog"] [role="alert"]'),
    ).toBeNull();
    await act(async () => source.push({ ...source.current }));
    expect(
      document.body.querySelectorAll('[data-sonner-toast][data-type="error"]'),
    ).toHaveLength(1);
  });

  test("关闭 toast 会通知 Rust，后续超时仍能重新弹出", async () => {
    const timeout = {
      kind: "error",
      message: "等待浏览器登录超时，请重试。",
    } as const;
    const source = new FakeBridge(snapshot({ notice: timeout }));
    await renderApp(source);
    await click(
      document.body.querySelector<HTMLElement>(
        "[data-sonner-toast] [data-close-button]",
      ) ?? undefined,
    );
    expect(source.calls).toEqual(["dismissNotice"]);
    await act(async () => source.push(snapshot({ notice: null })));
    await act(async () => source.push(snapshot({ notice: timeout })));
    await settle();
    // 已关闭的节点会保留到退出动画结束，只核验仍然活动的新通知。
    const active = document.body.querySelectorAll<HTMLElement>(
      '[data-sonner-toast][data-type="error"]:not([data-removed="true"])',
    );
    expect(active).toHaveLength(1);
    expect(text(active[0])).toContain(timeout.message);
  });

  test("登录超时的命令拒绝不叠加通用错误", async () => {
    const source = new FakeBridge(snapshot());
    source.signIn = async () => {
      source.push(
        snapshot({
          notice: { kind: "error", message: "等待浏览器登录超时，请重试。" },
        }),
      );
      throw new BridgeError("LOGIN_CALLBACK_FAILED", "login timed out");
    };
    await renderApp(source);
    await click(button(document.body, "使用浏览器登录"));
    expect(text(document.body)).toContain("等待浏览器登录超时，请重试。");
    expect(text(document.body)).not.toContain("操作没有完成");
  });

  test("其他 Rust 错误统一使用 toast，页面不保留错误块", async () => {
    const source = new FakeBridge(
      snapshot({
        phase: "signedIn",
        notice: { kind: "error", message: "请先登录，再发送文件。" },
      }),
    );
    const view = await renderApp(source);
    await settle();
    expect(
      view.host.querySelector('[data-sonner-toast][data-type="error"]')
        ?.textContent,
    ).toContain("请先登录，再发送文件。");
    expect(view.host.querySelector('main [role="alert"]')).toBeNull();
    expect(
      view.host.querySelector("[data-sonner-toast] [data-close-button]"),
    ).not.toBeNull();
  });

  test("点「知道了」告诉 Rust 收起提示", async () => {
    const source = new FakeBridge(
      snapshot({
        phase: "signedIn",
        notice: { kind: "info", message: "登录已失效，请重新登录。" },
      }),
    );
    const view = await renderApp(source);
    await settle();

    await click(button(view.host, "知道了"));
    expect(source.calls).toEqual(["dismissNotice"]);
  });

  test("随后的状态推送会替换掉旧提示", async () => {
    const source = new FakeBridge(
      snapshot({
        phase: "signedIn",
        notice: { kind: "info", message: "登录已失效，请重新登录。" },
      }),
    );
    const view = await renderApp(source);
    await settle();
    expect(text(view.host)).toContain("登录已失效，请重新登录。");

    await act(async () => {
      source.push(snapshot({ phase: "signedIn", notice: null }));
    });
    expect(text(view.host)).not.toContain("登录已失效，请重新登录。");
  });
});

/** 更新状态由顶部版本入口的浮层展示。 */
async function openUpdate(host: HTMLElement) {
  await click(
    host.querySelector<HTMLButtonElement>(
      'header button[title$=" · 软件更新"]',
    ) ?? undefined,
  );
}

function updateLine() {
  return document.body.querySelector('[data-testid="update-status"]')
    ?.textContent;
}

describe("自动更新", () => {
  test("从本机设置的软件更新入口打开顶部浮层并检查更新", async () => {
    const source = new FakeBridge(snapshot({ phase: "signedIn" }));
    const view = await renderApp(source);

    await navigateSettings(view.host);
    await click(button(view.host, "软件更新"));

    expect(document.body.querySelector("#desktop-update-panel")).not.toBeNull();
    await click(button(document.body, "检查更新"));
    expect(source.calls).toEqual(["updateCheck"]);
  });

  test("更新浮层写明走到哪一步；还没查过的时候可以查", async () => {
    const source = new FakeBridge(snapshot({ phase: "signedIn" }));
    const view = await renderApp(source);
    await openUpdate(view.host);

    expect(updateLine()).toBe("还没有查过有没有新版本。");
    expect(button(document.body, "立即更新并重新打开")).toBeUndefined();
    await click(button(document.body, "检查更新"));
    expect(source.calls).toEqual(["updateCheck"]);
  });

  test("新版下载好之后可以立刻换上", async () => {
    const source = new FakeBridge(
      snapshot({
        phase: "signedIn",
        update: { ...UPDATE, state: "ready", version: "0.1.432" },
      }),
    );
    const view = await renderApp(source);
    const icon = button(view.host, "立即更新并重新打开");
    expect(icon?.closest("header")).not.toBeNull();
    expect(icon?.textContent).toBe("");
    await click(icon);
    expect(source.calls).toEqual(["updateRestart"]);
    source.calls.length = 0;
    await openUpdate(view.host);

    expect(updateLine()).toBe(
      "新版本 0.1.432 已经准备好：空闲时自动换上，也可以现在就换。",
    );
    expect(button(document.body, "检查更新")).toBeUndefined();
    await click(button(document.body, "立即更新并重新打开"));
    expect(source.calls).toEqual(["updateRestart"]);
  });

  test("不自动更新的构建没有按钮", async () => {
    const source = new FakeBridge(
      snapshot({
        phase: "signedIn",
        update: { ...UPDATE, state: "unsupported" },
      }),
    );
    const view = await renderApp(source);
    await openUpdate(view.host);

    expect(updateLine()).toBe("这个构建不自动更新。");
    expect(button(document.body, "检查更新")).toBeUndefined();
    expect(button(document.body, "立即更新并重新打开")).toBeUndefined();
  });

  test("下载进度写成大小；没成的时候写明错误码", async () => {
    const downloading = new FakeBridge(
      snapshot({
        phase: "signedIn",
        update: {
          ...UPDATE,
          state: "downloading",
          version: "0.1.432",
          received: 524288,
          total: 8388608,
        },
      }),
    );
    const first = await renderApp(downloading);
    await openUpdate(first.host);
    expect(updateLine()).toBe("正在下载新版本 0.1.432：512 KB / 8.0 MB");
    // 正在下载的时候不去打断它。
    expect(button(document.body, "检查更新")?.disabled).toBe(true);
    await cleanup();

    const failed = new FakeBridge(
      snapshot({
        phase: "signedIn",
        update: {
          ...UPDATE,
          state: "failed",
          error: "UPDATE_UNREACHABLE",
        },
      }),
    );
    const second = await renderApp(failed);
    await openUpdate(second.host);
    expect(updateLine()).toBe("更新没有成（UPDATE_UNREACHABLE），稍后会再试。");
  });

  test("换新版没成时显示提示，不显示内部诊断", async () => {
    const source = new FakeBridge(
      snapshot({
        phase: "signedIn",
        update: { ...UPDATE, state: "ready", version: "0.1.432" },
      }),
    );
    source.failWith = new BridgeError("UPDATE_INSTALL_FAILED", "os error 5");
    const view = await renderApp(source);
    await openUpdate(view.host);

    await click(button(document.body, "立即更新并重新打开"));
    expect(text(view.host)).toContain("新版本没能装上，稍后会再试一次。");
    expect(text(view.host)).not.toContain("os error");
  });
});

describe("开机启动", () => {
  test("开关反映系统里的实际状态，点击后才请求修改", async () => {
    const source = new FakeBridge(
      snapshot({ phase: "signedIn", launchAtLogin: "disabled" }),
    );
    const view = await renderApp(source, "设置");
    await settle();

    expect(launchSwitch(view.host).getAttribute("aria-checked")).toBe("false");
    expect(source.calls).toEqual([]);

    await click(launchSwitch(view.host));
    expect(source.calls).toEqual(["setLaunchAtLogin:true"]);
    // 读回的结果由 Rust 经状态推送回来，界面不自行翻转。
    expect(launchSwitch(view.host).getAttribute("aria-checked")).toBe("false");

    await act(async () => {
      source.push(snapshot({ phase: "signedIn", launchAtLogin: "enabled" }));
    });
    expect(launchSwitch(view.host).getAttribute("aria-checked")).toBe("true");
  });

  test("不支持时禁用并说明原因", async () => {
    const source = new FakeBridge(
      snapshot({ phase: "signedIn", launchAtLogin: "unsupported" }),
    );
    const view = await renderApp(source, "设置");
    await settle();

    expect(launchSwitch(view.host).disabled).toBe(true);
    expect(text(view.host)).toContain("开发运行不设置开机启动。");
  });

  test("等待系统批准时不显示为已开启", async () => {
    const source = new FakeBridge(
      snapshot({ phase: "signedIn", launchAtLogin: "unknown" }),
    );
    const view = await renderApp(source, "设置");
    await settle();

    expect(launchSwitch(view.host).getAttribute("aria-checked")).toBe("false");
    expect(text(view.host)).toContain("等待系统批准后生效。");
  });

  test("系统拒绝修改时显示提示", async () => {
    const source = new FakeBridge(
      snapshot({ phase: "signedIn", launchAtLogin: "disabled" }),
    );
    source.failWith = new BridgeError("SYSTEM_REJECTED", "os error 5");
    const view = await renderApp(source, "设置");
    await settle();

    await click(launchSwitch(view.host));
    expect(text(view.host)).toContain("系统没有接受这个设置，请稍后重试。");
    expect(text(view.host)).not.toContain("os error");
  });
});

describe("传输", () => {
  test("传输行紧凑显示阶段指标，状态变化后移除过时速率且保留原操作", async () => {
    const metrics = {
      stage: "downloading" as const,
      transferredBytes: 1_048_576,
      elapsedMs: 2000,
      bytesPerSecond: 524_288,
    };
    const source = new FakeBridge(
      snapshot({
        phase: "signedIn",
        transfers: [transfer({ phase: "inProgress", progress: 0.5, metrics })],
      }),
    );
    const view = await renderApp(source);
    await settle();
    expect(text(view.host)).toContain(
      "正在接收 · 已传 1.0 MB · 用时 2 秒 · 512 KB/秒",
    );
    expect(button(view.host, "取消")).toBeDefined();
    await act(async () => {
      source.push(
        snapshot({
          phase: "signedIn",
          transfers: [
            transfer({
              phase: "complete",
              metrics: { ...metrics, stage: "receipt" },
            }),
          ],
        }),
      );
    });
    expect(text(view.host)).toContain("确认接收回执 · 已传 1.0 MB · 用时 2 秒");
    expect(text(view.host)).not.toContain("/秒");
    expect(button(view.host, "在文件夹中显示")).toBeDefined();
    await act(async () => {
      source.push(snapshot({ phase: "signedIn", transfers: [transfer()] }));
    });
    expect(text(view.host)).not.toContain("用时");
  });

  test("没登录时没有这一块；登录后没有记录时如实说还没有", async () => {
    const signedOut = await renderApp(new FakeBridge(snapshot()));
    await settle();
    expect(
      signedOut.host.querySelector(
        'section:not([hidden]) [data-slot="card-title"]',
      ),
    ).toBeNull();

    const view = await renderApp(
      new FakeBridge(snapshot({ phase: "signedIn" })),
    );
    await settle();
    expect(text(view.host)).toContain("还没有收发过文件。");
  });

  test("每条记录说清楚是谁发来的、多大的文件、现在怎么样", async () => {
    const source = new FakeBridge(
      snapshot({
        phase: "signedIn",
        transfers: [
          transfer({
            id: "t4",
            name: "视频.mp4",
            phase: "failed",
            progress: 0,
            failure: "diskFull",
          }),
          transfer({
            id: "t3",
            name: "报表.xlsx",
            phase: "cancelled",
            progress: 0,
          }),
          transfer({
            id: "t2",
            name: "会议录音.m4a",
            phase: "expired",
            progress: 0,
          }),
          transfer({
            id: "t5",
            name: "合同.pdf",
            phase: "queued",
            progress: 0,
          }),
          transfer({
            id: "t6",
            name: "照片.jpg",
            phase: "inProgress",
            progress: 0.452,
          }),
          transfer({ id: "t1", savedAs: "合同 (2).pdf" }),
        ],
      }),
    );
    const view = await renderApp(source);
    await settle();

    const page = text(view.host);
    expect(page).toContain("合同.pdf");
    expect(page).toContain("工作电脑 · 1.5 MB");
    expect(page).toContain("已存为「合同 (2).pdf」");
    expect(page).toContain("正在接收 45%");
    expect(page).toContain("等待接收…");
    expect(page).not.toContain("已保存");
    expect(page).toContain("接收失败：这台电脑的磁盘已满。");
    expect(page).toContain("对方撤回了，没有收到。");
    expect(page).toContain("过了时限，没有收到。");
    // 失败以警示的方式读出来。
    expect(view.host.querySelectorAll('[role="alert"]')).toHaveLength(1);
    expect(page).not.toContain("原因不明");
  });

  test("每一种失败原因都有自己的说法", async () => {
    for (const [failure, words] of [
      ["writeFailed", "文件没能写进接收文件夹"],
      ["verificationFailed", "收到的内容与发出的对不上"],
      ["cancelled", "已取消"],
    ] as const) {
      document.body.replaceChildren();
      const source = new FakeBridge(
        snapshot({
          phase: "signedIn",
          transfers: [transfer({ phase: "failed", progress: 0, failure })],
        }),
      );
      const view = await renderApp(source);
      await settle();
      expect(text(view.host)).toContain(`接收失败：${words}。`);
      await view.unmount();
    }
  });

  test("只有收好的文件能要求显示，而且只交出传输的标识", async () => {
    const source = new FakeBridge(
      snapshot({
        phase: "signedIn",
        transfers: [
          transfer(),
          transfer({ id: "t2", phase: "inProgress", progress: 0.3 }),
          transfer({
            id: "t3",
            phase: "failed",
            progress: 0,
            failure: "writeFailed",
          }),
        ],
      }),
    );
    const view = await renderApp(source);
    await settle();

    expect(buttons(view.host, "在文件夹中显示")).toHaveLength(1);
    await click(button(view.host, "在文件夹中显示"));
    expect(source.calls).toEqual(["revealReceived:t1"]);
  });

  test("文件已经不在时说明情况，不回显技术细节", async () => {
    const source = new FakeBridge(
      snapshot({ phase: "signedIn", transfers: [transfer()] }),
    );
    source.failWith = new BridgeError("NOT_SAVED", "no file for t1 on disk");
    const view = await renderApp(source);
    await settle();

    await click(button(view.host, "在文件夹中显示"));
    expect(text(view.host)).toContain("这个文件还没有保存到这台电脑上。");
    expect(text(view.host)).not.toContain("t1 on disk");
  });

  test("进度随状态推送更新，完成后出现显示按钮", async () => {
    const source = new FakeBridge(
      snapshot({
        phase: "signedIn",
        transfers: [transfer({ phase: "inProgress", progress: 0.2 })],
      }),
    );
    const view = await renderApp(source);
    await settle();
    expect(text(view.host)).toContain("正在接收 20%");
    expect(button(view.host, "在文件夹中显示")).toBeUndefined();

    await act(async () => {
      source.push(snapshot({ phase: "signedIn", transfers: [transfer()] }));
    });
    expect(text(view.host)).not.toContain("已保存");
    expect(button(view.host, "在文件夹中显示")).toBeDefined();
  });

  test("发出的传输按方向措辞；能取消的给「取消」，能重发的才给「重发」", async () => {
    const outgoing = (
      id: string,
      phase: TransferView["phase"],
      extra: Partial<TransferView> = {},
    ) => transfer({ id, direction: "out", phase, progress: 0, ...extra });
    const source = new FakeBridge(
      snapshot({
        phase: "signedIn",
        transfers: [
          outgoing("t8", "queued"),
          outgoing("t7", "inProgress", { progress: 0.3 }),
          outgoing("t6", "waiting", { progress: 1 }),
          outgoing("t5", "complete", { progress: 1 }),
          outgoing("t4", "declined"),
          outgoing("t3", "cancelled"),
          outgoing("t2", "expired"),
          outgoing("t1", "failed", {
            failure: "deviceOffline",
            retryable: true,
          }),
          outgoing("t0", "failed", { failure: "writeFailed" }),
        ],
      }),
    );
    const view = await renderApp(source);
    await settle();

    const page = text(view.host);
    expect(page).toContain("发给 工作电脑 · 1.5 MB");
    expect(page).toContain("等待发送…");
    expect(page).toContain("正在发送 30%");
    expect(page).toContain("已发出，等对方接收");
    expect(page).toContain("对方已收下");
    expect(page).toContain("对方拒收了。");
    expect(page).toContain("已取消。");
    expect(page).toContain("对方没有在时限内接收。");
    expect(page).toContain("发送失败：那台设备刚刚下线了。");
    expect(page).toContain("发送失败：对方设备没能把文件写下来。");
    // 还没到头的三条可以取消；只有文件没到服务端的那次失败可以重发。
    // 日程的每一行上也有"取消"：只在传输卡片里数。
    expect(buttons(card(view.host, "传输"), "取消")).toHaveLength(3);
    expect(buttons(card(view.host, "传输"), "重发")).toHaveLength(1);
    // 发出去的文件不在这台电脑上，没有"在文件夹中显示"。
    expect(buttons(card(view.host, "传输"), "在文件夹中显示")).toHaveLength(0);
  });

  test("取消与重发只交出传输的标识", async () => {
    const source = new FakeBridge(
      snapshot({
        phase: "signedIn",
        transfers: [
          transfer({
            id: "t2",
            direction: "out",
            phase: "waiting",
            progress: 1,
          }),
          transfer({
            id: "t1",
            direction: "out",
            phase: "failed",
            failure: "deviceOffline",
            retryable: true,
          }),
        ],
      }),
    );
    const view = await renderApp(source);
    await settle();

    // 两个按钮各属于各自的那条记录。
    const transfers = card(view.host, "传输");
    await click(button(transfers, "取消"));
    await click(button(transfers, "重发"));
    expect(source.calls).toEqual(["cancelTransfer:t2", "retryTransfer:t1"]);
  });

  test("点「发送文件」交给系统选择器；挑的文件读不出来时说明原因", async () => {
    const source = new FakeBridge(snapshot({ phase: "signedIn" }));
    const view = await renderApp(source);
    await settle();

    await click(button(view.host, "发送文件"));
    expect(source.calls).toEqual(["startSend"]);

    source.failWith = new BridgeError("FILE_UNREADABLE", "open /x/y: EACCES");
    await click(button(view.host, "发送文件"));
    expect(text(view.host)).toContain(
      "有文件读不出来，可能已被移走或没有权限。",
    );
    expect(text(view.host)).not.toContain("EACCES");
  });
});

describe("云盘", () => {
  test("列出云盘里的文件与已用空间；没登录时没有这一块", async () => {
    const signedOut = await renderApp(new FakeBridge(snapshot()), "云盘");
    await settle();
    expect(
      signedOut.host.querySelector(
        'section:not([hidden]) [data-slot="card-title"]',
      ),
    ).toBeNull();

    const source = new FakeBridge(snapshot({ phase: "signedIn" }));
    const view = await renderApp(source, "云盘");
    await settle();
    const page = text(view.host);
    expect(page).toContain("已用: 1.5 MB · 服务器可用: 2.0 GB");
    expect(
      card(view.host, "云盘").querySelector('[role="progressbar"]'),
    ).toBeNull();
    expect(page).toContain("季度报表.xlsx");
    expect(page).toContain("512 KB · 2026/11/24");
    expect(page).toContain("合同.pdf");
    expect(source.calls).toEqual([]);
  });

  test("名单还没拿回来时向 Rust 要一次，不反复要", async () => {
    const source = new FakeBridge(snapshot({ phase: "signedIn", drive: null }));
    const view = await renderApp(source, "云盘");
    await settle();
    expect(source.calls).toEqual(["driveRefresh"]);
    expect(text(view.host)).toContain("正在读取云盘…");

    // 还是没拿到：不重复要。
    await act(async () => {
      source.push(snapshot({ phase: "signedIn", drive: null }));
    });
    await settle();
    expect(source.calls).toEqual(["driveRefresh"]);
  });

  test("上传交给系统选择器；取回只交出文件的标识", async () => {
    const source = new FakeBridge(snapshot({ phase: "signedIn" }));
    const view = await renderApp(source, "云盘");
    await settle();

    await click(button(view.host, "上传"));
    await click(button(view.host, "取回"));
    expect(source.calls).toEqual(["driveUpload", "driveDownload:file-1"]);
  });

  test("旧服务的平铺退路保留读取，但禁用删除并提示升级回收站", async () => {
    const source = new FakeBridge(snapshot({ phase: "signedIn" }));
    const view = await renderApp(source, "云盘");
    await settle();

    await click(button(view.host, "删除"));
    expect(source.calls).toEqual([]);
    expect(button(view.host, "删除")?.disabled).toBe(true);
    expect(button(card(view.host, "云盘"), "确认删除") === undefined).toBe(
      true,
    );
    expect(text(view.host)).toContain("服务端尚不支持回收站");
  });

  test("存进云盘、从云盘取回，各说各的", async () => {
    const toDrive = (extra: Partial<TransferView>) =>
      transfer({
        direction: "out",
        target: "drive",
        peer: "云盘",
        progress: 0,
        ...extra,
      });
    const source = new FakeBridge(
      snapshot({
        phase: "signedIn",
        transfers: [
          toDrive({ id: "t5", phase: "queued" }),
          toDrive({ id: "t4", phase: "inProgress", progress: 0.6 }),
          toDrive({
            id: "t3",
            name: "已上传的资料.pdf",
            phase: "complete",
            progress: 1,
          }),
          toDrive({
            id: "t2",
            phase: "failed",
            failure: "quotaExceeded",
            retryable: true,
          }),
          transfer({
            id: "t1b",
            target: "drive",
            peer: "云盘",
            name: "旧资料.pdf",
            phase: "failed",
            failure: "vanished",
          }),
          transfer({
            id: "t1",
            target: "drive",
            peer: "云盘",
            name: "合同.pdf",
          }),
        ],
      }),
    );
    const view = await renderApp(source, "文件传输");
    await settle();
    const page = text(view.host);
    expect(page).toContain("等待上传");
    expect(page).toContain("正在上传到云盘 60%");
    expect(page).toContain("已存到云盘");
    expect(page).toContain("没能存进云盘：服务器实际磁盘空间不足。");
    expect(page).toContain("取回失败：云盘里已经没有这个文件了。");
    expect(page).toContain("已取回");
    const completed = view.host.querySelector<HTMLElement>(
      'article[aria-label="已上传的资料.pdf"]',
    );
    expect(completed).not.toBeNull();
    const completedText = completed ? text(completed) : "";
    expect(completedText).toContain("已存到云盘 · 1.5 MB");
    expect(completedText.match(/云盘/g)).toHaveLength(1);
    expect(page).not.toContain("发给 云盘");
    expect(page).not.toContain("来自 云盘");
    // 存进云盘的文件不经过接收位置：只有取回来的那个能"在文件夹中显示"。
    expect(buttons(view.host, "在文件夹中显示")).toHaveLength(1);
    expect(buttons(view.host, "重发")).toHaveLength(1);
  });

  test("云盘是空的时候如实说", async () => {
    const source = new FakeBridge(
      snapshot({
        phase: "signedIn",
        drive: { ...DRIVE, items: [], usedBytes: 0 },
      }),
    );
    const view = await renderApp(source, "云盘");
    await settle();
    expect(text(view.host)).toContain("云盘里还没有文件。");
    expect(text(view.host)).toContain("已用: 0 B · 服务器可用: 2.0 GB");
  });
});

describe("右键菜单", () => {
  test("不是 Windows 的打包运行时没有这一项", async () => {
    const source = new FakeBridge(
      snapshot({ phase: "signedIn", sendMenu: "unsupported" }),
    );
    const view = await renderApp(source, "设置");
    await settle();
    expect(text(view.host)).not.toContain("右键菜单");
    expect(text(view.host)).toContain("接收位置");
  });

  test("开着时说明它在哪儿，点开关只把要改成什么交给 Rust", async () => {
    const source = new FakeBridge(
      snapshot({ phase: "signedIn", sendMenu: "enabled" }),
    );
    const view = await renderApp(source, "设置");
    await settle();
    expect(text(view.host)).toContain("右键菜单");
    expect(text(view.host)).toContain(
      "右键发送文件，或为文件夹开启静态服务；文件夹空白处也可使用。",
    );
    expect(text(view.host)).not.toContain("显示更多选项");
    const toggle = view.host.querySelector<HTMLButtonElement>(
      '[aria-label="Assemble 文件与文件夹右键菜单"]',
    );
    if (!toggle) throw new Error("没有找到右键菜单开关");
    expect(toggle.getAttribute("aria-checked")).toBe("true");

    await click(toggle);
    expect(source.calls).toEqual(["setSendMenu:false"]);
    // 结果由 Rust 经状态推送回来，界面不自行翻转。
    expect(toggle.getAttribute("aria-checked")).toBe("true");
  });

  test("关掉时如实说菜单里没有它", async () => {
    const source = new FakeBridge(
      snapshot({ phase: "signedIn", sendMenu: "disabled" }),
    );
    const view = await renderApp(source, "设置");
    await settle();
    expect(
      view.host
        .querySelector(
          '[role="switch"][aria-label="Assemble 文件与文件夹右键菜单"]',
        )
        ?.getAttribute("aria-checked"),
    ).toBe("false");
  });

  test("系统不让改时显示固定文案", async () => {
    const source = new FakeBridge(
      snapshot({ phase: "signedIn", sendMenu: "disabled" }),
    );
    source.failWith = new BridgeError("SYSTEM_REJECTED", "os error 5");
    const view = await renderApp(source, "设置");
    await settle();
    const toggle = view.host.querySelector<HTMLButtonElement>(
      '[aria-label="Assemble 文件与文件夹右键菜单"]',
    );
    if (!toggle) throw new Error("没有找到右键菜单开关");
    await click(toggle);
    expect(text(view.host)).toContain("系统没有接受这个设置，请稍后重试。");
    expect(text(view.host)).not.toContain("os error");
  });
});

describe("接收位置", () => {
  test("默认是下载/Assemble，点「更改」由系统选择器来挑", async () => {
    const source = new FakeBridge(snapshot({ phase: "signedIn" }));
    const view = await renderApp(source, "设置");
    await settle();

    expect(text(view.host)).toContain("下载/Assemble");
    expect(button(view.host, "恢复默认")).toBeUndefined();

    await click(button(view.host, "更改"));
    expect(source.calls).toEqual(["chooseReceiveFolder"]);
  });

  test("选了文件夹之后只显示它的名字，可以恢复默认", async () => {
    const source = new FakeBridge(
      snapshot({
        phase: "signedIn",
        receive: { customFolder: "工作资料", displayPath: null },
      }),
    );
    const view = await renderApp(source, "设置");
    await settle();

    expect(text(view.host)).toContain("「工作资料」文件夹");
    expect(text(view.host)).not.toContain("下载/Assemble");

    await click(button(view.host, "恢复默认"));
    expect(source.calls).toEqual(["resetReceiveFolder"]);
    // 结果由 Rust 经状态推送回来，界面不自行改写。
    expect(text(view.host)).toContain("「工作资料」文件夹");

    await act(async () => {
      source.push(snapshot({ phase: "signedIn" }));
    });
    expect(text(view.host)).toContain("下载/Assemble");
    expect(button(view.host, "恢复默认")).toBeUndefined();
  });

  test("选的文件夹不能用时说明原因", async () => {
    const source = new FakeBridge(snapshot({ phase: "signedIn" }));
    source.failWith = new BridgeError("INVALID_RECEIVE_FOLDER", "NotDirectory");
    const view = await renderApp(source, "设置");
    await settle();

    await click(button(view.host, "更改"));
    expect(text(view.host)).toContain(
      "这个文件夹不能用来保存收到的文件，请换一个。",
    );
    expect(text(view.host)).not.toContain("NotDirectory");
  });

  test("Windows 展示系统给出的完整目录，更改和恢复默认后跟随状态更新", async () => {
    const defaultPath = "D:\\系统下载\\Assemble";
    const source = new FakeBridge(
      snapshot({
        phase: "signedIn",
        receive: { customFolder: null, displayPath: defaultPath },
      }),
    );
    const view = await renderApp(source, "设置");
    await settle();
    expect(text(card(view.host, "本机"))).toContain(defaultPath);
    expect(text(card(view.host, "本机"))).not.toContain("下载/Assemble");
    expect(button(view.host, "恢复默认")).toBeUndefined();

    const customPath = "E:\\工作资料\\本年度归档资料\\收件文件夹";
    await act(async () => {
      source.push(
        snapshot({
          phase: "signedIn",
          receive: { customFolder: "收件文件夹", displayPath: customPath },
        }),
      );
    });
    const location = [...view.host.querySelectorAll("p")].find(
      (p) => p.textContent === customPath,
    );
    expect(location?.classList.contains("wrap-anywhere")).toBe(true);
    expect(location?.classList.contains("truncate")).toBe(false);
    await click(button(view.host, "恢复默认"));
    expect(source.calls).toEqual(["resetReceiveFolder"]);

    await act(async () => {
      source.push(
        snapshot({
          phase: "signedIn",
          receive: { customFolder: null, displayPath: defaultPath },
        }),
      );
    });
    expect(text(card(view.host, "本机"))).toContain(defaultPath);
    expect(button(view.host, "恢复默认")).toBeUndefined();
  });
});

describe("订阅生命周期", () => {
  test("卸载后不再接收状态", async () => {
    const source = new FakeBridge(snapshot());
    const view = await renderApp(source);
    await settle();
    expect(source.listenerCount).toBe(1);

    await view.unmount();
    expect(source.listenerCount).toBe(0);
    await act(async () => {
      source.push(snapshot({ phase: "signedIn" }));
    });
    expect(text(view.host)).toBe("");
  });
});

describe("设备", () => {
  test("列出账户里的全部设备，标出本机与在线情况", async () => {
    const source = new FakeBridge(
      snapshot({ phase: "signedIn", devices: [{ ...DEVICE }, { ...OTHER }] }),
    );
    const view = await renderApp(source, "账户");
    await settle();

    const page = text(view.host);
    expect(page).toContain("MacBook-Pro");
    expect(page).toContain("本机");
    expect(page).toContain("工作电脑");
    expect(page).toContain("Windows · 离线");
    expect(page).toContain("Mac · 在线");
    // 本机不能被改名或移除；别的设备可以。
    expect(buttons(view.host, "改名")).toHaveLength(1);
    expect(buttons(view.host, "移除")).toHaveLength(1);
  });

  test("没登录时不显示设备，哪怕状态里残留着设备", async () => {
    const source = new FakeBridge(snapshot({ devices: [{ ...OTHER }] }));
    const view = await renderApp(source, "账户");
    await settle();
    expect(text(view.host)).not.toContain("工作电脑");
    expect(text(view.host)).not.toContain("设备");
  });

  test("别的设备上线或下线时跟着状态推送更新", async () => {
    const source = new FakeBridge(
      snapshot({ phase: "signedIn", devices: [{ ...DEVICE }, { ...OTHER }] }),
    );
    const view = await renderApp(source, "账户");
    await settle();
    expect(text(view.host)).toContain("Windows · 离线");

    await act(async () => {
      source.push(
        snapshot({
          phase: "signedIn",
          devices: [{ ...DEVICE }, { ...OTHER, online: true }],
        }),
      );
    });
    expect(text(view.host)).toContain("Windows · 在线");
  });

  test("给别的设备改名", async () => {
    const source = new FakeBridge(
      snapshot({ phase: "signedIn", devices: [{ ...DEVICE }, { ...OTHER }] }),
    );
    const view = await renderApp(source, "账户");
    await settle();

    await click(button(view.host, "改名"));
    // 从当前名字开始改。
    expect(textField(card(view.host, "设备")).value).toBe("工作电脑");
    await typeInto(card(view.host, "设备"), "公司的电脑");
    await click(button(view.host, "保存"));

    expect(source.calls).toEqual(["renameDevice:device-2:公司的电脑"]);
  });

  test("名字没变就不发请求，空名字在本地拦下", async () => {
    const source = new FakeBridge(
      snapshot({ phase: "signedIn", devices: [{ ...DEVICE }, { ...OTHER }] }),
    );
    const view = await renderApp(source, "账户");
    await settle();

    await click(button(view.host, "改名"));
    await click(button(view.host, "保存"));
    expect(source.calls).toEqual([]);
    expect(button(view.host, "改名")).toBeDefined();

    await click(button(view.host, "改名"));
    await typeInto(card(view.host, "设备"), "   ");
    await click(button(view.host, "保存"));
    expect(source.calls).toEqual([]);
    expect(text(view.host)).toContain("名字不能为空");
    // 还停在编辑状态，可以直接改。
    expect(textField(view.host)).toBeDefined();
  });

  test("移除别的设备要先确认", async () => {
    const source = new FakeBridge(
      snapshot({ phase: "signedIn", devices: [{ ...DEVICE }, { ...OTHER }] }),
    );
    const view = await renderApp(source, "账户");
    await settle();

    await click(button(view.host, "移除"));
    // 只是把按钮换成确认，还没有发请求。
    expect(source.calls).toEqual([]);
    await click(button(card(view.host, "设备"), "取消"));
    expect(button(card(view.host, "设备"), "移除")).toBeDefined();

    await click(button(view.host, "移除"));
    await click(button(view.host, "确认移除"));
    expect(source.calls).toEqual(["removeDevice:device-2"]);
  });

  test("改动失败时显示固定文案，不回显技术细节", async () => {
    const source = new FakeBridge(
      snapshot({ phase: "signedIn", devices: [{ ...DEVICE }, { ...OTHER }] }),
    );
    source.failWith = new BridgeError("NOT_FOUND", "devices/abc row not found");
    const view = await renderApp(source, "账户");
    await settle();

    await click(button(view.host, "移除"));
    await click(button(view.host, "确认移除"));
    expect(text(view.host)).toContain("这台设备已经不在账户里了。");
    expect(text(view.host)).not.toContain("row not found");
  });
});
