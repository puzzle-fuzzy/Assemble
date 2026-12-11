import { afterEach, expect, test } from "bun:test";
import { setLanguage } from "@assemble/display";
import type { SystemNotification } from "@assemble/ui/lib/system-notifications";
import { act } from "react";
import { App } from "./App";
import { BridgeError } from "./lib/bridge";
import {
  DesktopMessagesPage,
  DesktopMessagesProvider,
} from "./SystemNotifications";
import {
  cleanup,
  click,
  errorToastText,
  render,
  settle,
} from "./test-support/dom";
import {
  ACCOUNT,
  FakeBridge,
  signedIn,
  snapshot,
  transfer,
} from "./test-support/fakes";

afterEach(async () => {
  await cleanup();
  setLanguage("zh-CN");
});
const notice: SystemNotification = {
  id: "system-file",
  revision: 2,
  content: {
    type: "transferFailed",
    transferId: "t1",
    name: "中文 <合同>.pdf",
    localDiskFull: true,
  },
  level: "error",
  createdAt: "2026-11-26T01:00:00.000Z",
  updatedAt: "2026-11-26T01:00:00.000Z",
  resolvedAt: null,
  readAt: null,
};
const received: SystemNotification = {
  ...notice,
  id: "received-file",
  revision: 1,
  level: "info",
  content: {
    type: "transferReceived",
    transferId: "received",
    name: "资料 <script>.zip",
    peer: "另一台电脑",
    size: 1024,
  },
};
function button(name: string, host: ParentNode = document) {
  const found = [...host.querySelectorAll<HTMLButtonElement>("button")].find(
    (item) =>
      (item.getAttribute("aria-label") ?? item.textContent?.trim()) === name,
  );
  if (!found) throw new Error(`missing button ${name}`);
  return found;
}
function messages() {
  const view = document.querySelector<HTMLElement>("#view-messages");
  if (!view) throw Error("messages page missing");
  return view;
}

test("消息同步失败会自动重试，不使用弹窗且不提供刷新按钮", async () => {
  const source = new FakeBridge(snapshot());
  source.failWith = new BridgeError(
    "notification_store_unavailable",
    "private Rust disk path",
  );
  await render(
    <DesktopMessagesProvider
      source={source}
      scope="account"
      view={{ items: [], available: true }}
    >
      <DesktopMessagesPage
        onNavigate={() => {}}
        canNavigate={() => false}
        onShowTransfers={() => {}}
      />
    </DesktopMessagesProvider>,
  );
  await act(async () => window.dispatchEvent(new Event("focus")));
  await settle();
  expect(errorToastText()).toContain("正在自动重试");
  expect(document.querySelector('[role="dialog"]')).toBeNull();
  source.failWith = null;
  await act(async () => window.dispatchEvent(new Event("focus")));
  await settle();
  expect(errorToastText()).not.toContain("正在自动重试");
  expect(document.body.textContent).toContain("暂无消息");
  expect(
    source.calls.filter((call) => call === "systemNotificationsRefresh"),
  ).toHaveLength(2);
});

test("铃铛打开右侧消息页，侧栏不再有文件传输，折叠仍保留消息与唯一入口", async () => {
  const source = new FakeBridge(
    snapshot({
      phase: "signedIn",
      systemNotifications: { items: [received], available: true },
    }),
  );
  const view = await render(<App windowsTitlebar bridge={source} />);
  await settle();
  const bell = () => button("消息，有未读消息");
  expect(bell().closest('[data-slot="sidebar-footer"]')).not.toBeNull();
  expect(
    view.host.querySelector('nav button[aria-label="文件传输"]'),
  ).toBeNull();
  expect(
    view.host
      .querySelector<HTMLElement>('[data-slot="sidebar-wrapper"]')
      ?.style.getPropertyValue("--sidebar-width"),
  ).toBe("20rem");
  expect(
    view.host.querySelector('section[id^="view-"]:not([hidden])')?.id,
  ).toBe("view-drive");
  await click(bell());
  const page = messages();
  expect(page.hidden).toBe(false);
  expect(document.querySelector('[role="dialog"]')).toBeNull();
  await act(async () =>
    window.dispatchEvent(
      new KeyboardEvent("keydown", { key: "b", ctrlKey: true, bubbles: true }),
    ),
  );
  await settle();
  expect(messages()).toBe(page);
  expect(bell().closest("header")).not.toBeNull();
  expect(
    document.querySelectorAll('button[aria-label="消息，有未读消息"]'),
  ).toHaveLength(1);
});

test("收件消息显示来源和文件名，打开文件夹只传标识，已读以 Rust 快照为准", async () => {
  const initial = snapshot({
    phase: "signedIn",
    transfers: [
      transfer({
        id: "received",
        direction: "in",
        target: "device",
        phase: "complete",
        name: "资料 <script>.zip",
      }),
    ],
    systemNotifications: { items: [received], available: true },
  });
  const source = new FakeBridge(initial);
  await render(<App bridge={source} />);
  await click(button("消息，有未读消息"));
  expect(messages().textContent).toContain("收到文件：资料 <script>.zip");
  expect(messages().textContent).toContain("另一台电脑");
  expect(document.querySelector("script")).toBeNull();
  await click(button("打开文件夹", messages()));
  expect(source.calls).toContain("revealReceived:received");
  expect(source.calls).toContain("systemNotificationsRead:received-file");
  expect(button("消息，有未读消息")).toBeTruthy();
  await act(async () =>
    source.push({
      ...initial,
      systemNotifications: {
        items: [{ ...received, readAt: "2026-11-26T01:01:00.000Z" }],
        available: true,
      },
    }),
  );
  expect(button("消息")).toBeTruthy();
  expect(document.querySelector('[role="dialog"]')).toBeNull();
  await click(button("发送文件", messages()));
  expect(source.calls).toContain("startSend");
});

test("失败消息定位到传输任务，保留重试和取消入口", async () => {
  const source = new FakeBridge(
    snapshot({
      phase: "signedIn",
      transfers: [
        transfer({
          id: "t1",
          name: "中文 <合同>.pdf",
          phase: "failed",
          failure: "diskFull",
        }),
      ],
      systemNotifications: { items: [notice], available: true },
    }),
  );
  await render(<App bridge={source} />);
  await click(button("消息，有未读消息"));
  await click(button("查看传输", messages()));
  expect(source.calls).toContain("systemNotificationsRead:system-file");
  expect(document.activeElement?.id).toBe("transfer-t1");
  expect(document.querySelector<HTMLElement>("#view-transfers")?.hidden).toBe(
    false,
  );
  await click(button("返回消息"));
  expect(messages().hidden).toBe(false);
});

test("打开文件夹失败不标已读，失效收件保留记录但禁用定位", async () => {
  const initial = snapshot({
    phase: "signedIn",
    transfers: [
      transfer({
        id: "received",
        direction: "in",
        target: "device",
        phase: "complete",
      }),
    ],
    systemNotifications: { items: [received], available: true },
  });
  const source = new FakeBridge(initial);
  await render(<App bridge={source} />);
  await click(button("消息，有未读消息"));
  source.failWith = new BridgeError("NOT_SAVED", "private file path");
  await click(button("打开文件夹", messages()));
  expect(
    source.calls.some((call) => call.startsWith("systemNotificationsRead:")),
  ).toBe(false);
  expect(errorToastText()).not.toContain("private file path");
  source.failWith = null;
  await act(async () => source.push({ ...initial, transfers: [] }));
  expect(button("打开文件夹", messages()).disabled).toBe(true);
  expect(messages().textContent).toContain("资料 <script>.zip");
});

test("已读保存失败保留未读并随语言切换，账户切换取消旧反馈", async () => {
  const initial = snapshot({
    phase: "signedIn",
    systemNotifications: { items: [notice], available: true },
  });
  const source = new FakeBridge(initial);
  await render(<App bridge={source} />);
  await click(button("消息，有未读消息"));
  source.failWith = new BridgeError(
    "notification_store_unavailable",
    "private Rust disk path",
  );
  await click(button("标为已读", messages()));
  expect(errorToastText()).toContain("已读状态未能保存");
  await act(async () => setLanguage("en"));
  expect(errorToastText()).toContain("The read status could not be saved");
  const gate = Promise.withResolvers<ReturnType<typeof snapshot>>();
  source.failWith = null;
  source.systemNotificationsRead = () => gate.promise;
  await click(button("Mark as read", messages()));
  await act(async () =>
    source.push({
      ...snapshot({ phase: "signedIn" }),
      session: signedIn({ ...ACCOUNT, id: "another-account" }),
    }),
  );
  await act(async () =>
    gate.reject(new BridgeError("NETWORK", "private old account")),
  );
  await settle();
  expect(messages().textContent).not.toContain("中文 <合同>.pdf");
  expect(errorToastText()).not.toContain("private old account");
});
