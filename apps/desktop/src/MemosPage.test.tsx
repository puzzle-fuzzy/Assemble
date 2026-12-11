import { afterEach, beforeEach, expect, test } from "bun:test";
import { setLanguage } from "@assemble/display";
import { act } from "react";
import { App } from "@/App";
import { BridgeError } from "@/lib/bridge";
import type { Memo, MemoBridge } from "@/lib/memos";
import { MemosPage } from "@/MemosPage";
import {
  button,
  cleanup,
  click,
  errorToastText,
  field,
  fill,
  render,
  settle,
  text,
} from "@/test-support/dom";
import { ACCOUNT, FakeBridge, signedIn, snapshot } from "@/test-support/fakes";

beforeEach(() => setLanguage("zh-CN"));
afterEach(async () => {
  await cleanup();
  setLanguage("zh-CN");
});

const original: Memo = {
  id: "memo-first",
  version: 1,
  title: "常用文本",
  text: `  第一行\n<script>不是网页</script>\n${"完整原文".repeat(70)}`,
  createdAt: "2026-11-26T01:02:03.000Z",
  updatedAt: "2026-11-26T01:02:03.000Z",
};
function fake() {
  const state = {
    account: "account-1",
    records: new Map<string, Memo[]>([
      ["account-1", [original]],
      ["account-2", []],
    ]),
    calls: [] as { action: string; value: unknown }[],
    failCopy: false,
    failCreate: false,
    failList: false,
  };
  const read = (id: string) => {
    const record = state.records
      .get(state.account)
      ?.find((memo) => memo.id === id);
    if (!record) throw new BridgeError("NOT_FOUND", "private diagnostic");
    return record;
  };
  const source: MemoBridge = {
    async list(query) {
      state.calls.push({ action: "list", value: { ...query } });
      if (state.failList)
        throw new BridgeError("NETWORK", "private diagnostic");
      const rows = (state.records.get(state.account) ?? []).filter((memo) =>
        `${memo.title} ${memo.text}`.includes(query.q),
      );
      return {
        items: rows
          .slice((query.page - 1) * query.pageSize, query.page * query.pageSize)
          .map(({ text, ...memo }) => ({
            ...memo,
            preview: text.slice(0, 200),
          })),
        total: rows.length,
        page: query.page,
        pageSize: query.pageSize,
      };
    },
    async get(id) {
      state.calls.push({ action: "get", value: id });
      return read(id);
    },
    async create(content, requestId) {
      state.calls.push({ action: "create", value: { content, requestId } });
      if (state.failCreate)
        throw new BridgeError("NETWORK", "private diagnostic");
      const memo = { ...original, ...content, id: requestId };
      state.records.get(state.account)?.unshift(memo);
      return memo;
    },
    async update(id, version, content) {
      state.calls.push({ action: "update", value: { id, version, content } });
      const previous = read(id);
      if (version !== previous.version)
        throw new BridgeError("VERSION_CONFLICT", "private diagnostic");
      const memo = { ...previous, ...content, version: version + 1 };
      state.records.set(
        state.account,
        (state.records.get(state.account) ?? []).map((item) =>
          item.id === id ? memo : item,
        ),
      );
      return memo;
    },
    async remove(id, version) {
      state.calls.push({ action: "remove", value: { id, version } });
      state.records.set(
        state.account,
        (state.records.get(state.account) ?? []).filter(
          (memo) => memo.id !== id,
        ),
      );
    },
    async copy(id) {
      if (state.failCopy)
        throw new BridgeError("SYSTEM_REJECTED", "private clipboard error");
      state.calls.push({ action: "copy", value: { id, text: read(id).text } });
    },
  };
  return { state, source };
}
const noAccess = () => {};

test("自动同步发现会话失效时清掉私人消息与草稿，再请求登录", async () => {
  const { source } = fake();
  let login = 0;
  const view = await render(
    <MemosPage
      source={source}
      accountId="account-1"
      onSignIn={() => {
        login++;
      }}
    />,
  );
  await settle();
  await fill(view.host, "文本内容", "不能留在失效会话的草稿");
  source.list = async () => {
    throw new BridgeError("UNAUTHORIZED", "expired");
  };
  await act(async () => {
    window.dispatchEvent(new Event("online"));
  });
  await settle();
  expect(login).toBe(1);
  expect(text(view.host)).not.toContain(original.text);
  expect((field(view.host, "文本内容") as HTMLTextAreaElement).value).toBe("");
});

test("其他设备修改和新增消息自动出现，发送草稿与编辑草稿不被覆盖", async () => {
  const { source, state } = fake();
  const view = await render(
    <MemosPage source={source} accountId="account-1" onSignIn={noAccess} />,
  );
  await settle();
  await fill(view.host, "文本内容", "尚未发送的草稿");
  state.records.set("account-1", [
    { ...original, version: 2, text: "其他设备修改" },
    { ...original, id: "new-message", title: "新消息", text: "其他设备新增" },
  ]);
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
  await settle();
  expect(text(view.host)).toContain("其他设备修改");
  expect(text(view.host)).toContain("其他设备新增");
  expect((field(view.host, "文本内容") as HTMLTextAreaElement).value).toBe(
    "尚未发送的草稿",
  );
  await fill(view.host, "文本内容", "");
  await click(button(view.host, "编辑：常用文本"));
  await fill(view.host, "文本内容", "尚未保存的编辑");
  state.records.set("account-1", [
    { ...original, version: 3, text: "更晚的远端修改" },
  ]);
  await act(async () => {
    window.dispatchEvent(new Event("online"));
  });
  await settle();
  expect(text(view.host)).toContain("更晚的远端修改");
  expect((field(view.host, "文本内容") as HTMLTextAreaElement).value).toBe(
    "尚未保存的编辑",
  );
  expect(button(view.host, "刷新")).toBeUndefined();
});
async function submit(host: HTMLElement) {
  const form = host.querySelector('form[aria-label="发送备忘录"]');
  if (!form) throw new Error("memo composer missing");
  await act(async () => {
    form.dispatchEvent(
      new Event("submit", { bubbles: true, cancelable: true }),
    );
  });
  await settle();
}
async function menu(host: HTMLElement, title: string, action: string) {
  const trigger = button(host, `更多操作：${title}`);
  if (!trigger) throw new Error("memo menu missing");
  await act(async () => {
    trigger.focus();
    trigger.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
    );
  });
  await settle();
  const item = [
    ...document.body.querySelectorAll<HTMLElement>('[role="menuitem"]'),
  ].find((item) => item.textContent === action);
  await click(item);
}

test("未登录不进入备忘录，也不读取个人数据", async () => {
  const { source, state } = fake();
  const auth = new FakeBridge(snapshot());
  const view = await render(<App bridge={auth} memoBridge={source} />);
  await settle();
  expect(button(view.host, "备忘录")).toBeUndefined();
  expect(text(document.body)).toContain("需要登录");
  expect(state.calls).toHaveLength(0);
  await click(button(document.body, "使用浏览器登录"));
  expect(auth.calls).toEqual(["signIn"]);
});

test("消息展示完整纯文本，发送失败保留草稿和请求键，成功后清空并加入对话", async () => {
  const { source, state } = fake();
  const view = await render(
    <MemosPage source={source} accountId="account-1" onSignIn={noAccess} />,
  );
  await settle();
  expect(
    view.host.querySelector('[data-slot="bubble-content"]')?.textContent,
  ).toBe(original.text);
  expect(view.host.querySelector("table")).toBeNull();
  expect(document.body.querySelector("script")).toBeNull();
  await click(button(view.host, "复制：常用文本"));
  expect(state.calls.at(-1)).toEqual({
    action: "copy",
    value: { id: original.id, text: original.text },
  });
  await menu(view.host, "常用文本", "详情");
  const dialog = document.body.querySelector<HTMLElement>('[role="dialog"]');
  if (!dialog) throw new Error("memo details missing");
  expect((field(dialog, "文本内容") as HTMLTextAreaElement).value).toBe(
    original.text,
  );
  await click(button(dialog, "关闭"));
  const raw = " 前后空格 \n\t带换行🙂\n";
  await fill(view.host, "文本内容", raw);
  state.failCreate = true;
  await submit(view.host);
  expect(errorToastText()).toContain("操作未完成，请重试");
  expect((field(view.host, "文本内容") as HTMLTextAreaElement).value).toBe(raw);
  const before = state.calls
    .filter((call) => call.action === "create")
    .at(-1)?.value;
  state.failCreate = false;
  await submit(view.host);
  expect(
    state.calls.filter((call) => call.action === "create").at(-1)?.value,
  ).toEqual(before);
  expect(state.records.get("account-1")?.[0]).toMatchObject({
    title: "前后空格",
    text: raw,
  });
  expect((field(view.host, "文本内容") as HTMLTextAreaElement).value).toBe("");
  expect(
    view.host.querySelectorAll('[data-slot="bubble-content"]'),
  ).toHaveLength(2);
});

test("账号切换卸载旧草稿和消息，切回重新读取原账号", async () => {
  const { source, state } = fake();
  const auth = new FakeBridge(snapshot({ phase: "signedIn" }));
  const view = await render(<App bridge={auth} memoBridge={source} />);
  await settle();
  await click(button(view.host, "备忘录"));
  await settle();
  expect(view.host.textContent).toContain(original.text);
  await fill(view.host, "文本内容", "未保存草稿");
  state.account = "account-2";
  await act(async () =>
    auth.push({
      ...snapshot({ phase: "signedIn" }),
      session: signedIn({
        ...ACCOUNT,
        id: "account-2",
        displayName: "第二个账号",
      }),
    }),
  );
  await settle();
  expect((field(view.host, "文本内容") as HTMLTextAreaElement).value).toBe("");
  expect(view.host.textContent).not.toContain(original.text);
  expect(view.host.textContent).toContain("还没有备忘录");
  state.account = "account-1";
  await act(async () => auth.push(snapshot({ phase: "signedIn" })));
  await settle();
  expect(view.host.textContent).toContain(original.text);
});

test("更早消息追加到顶部，搜索重置历史，切换语言不重读正文，复制错误可重试", async () => {
  const { source, state } = fake();
  state.records.set(
    "account-1",
    Array.from({ length: 21 }, (_, index) => ({
      ...original,
      id: `memo-${index}`,
      title: `第${index}条`,
      text: `第${index}条正文`,
    })),
  );
  const view = await render(
    <MemosPage source={source} accountId="account-1" onSignIn={noAccess} />,
  );
  await settle();
  const bodies = () =>
    [...view.host.querySelectorAll('[data-slot="bubble-content"]')].map(
      (el) => el.textContent,
    );
  expect(bodies()).toHaveLength(10);
  expect(bodies().at(-1)).toBe("第0条正文");
  await click(button(view.host, "加载更早记录"));
  expect(bodies()).toHaveLength(20);
  expect(bodies()[0]).toBe("第19条正文");
  expect(
    state.calls.filter((call) => call.action === "list").at(-1)?.value,
  ).toMatchObject({ page: 2 });
  await fill(view.host, "搜索备忘录", "第0条");
  await click(button(view.host, "搜索"));
  expect(
    state.calls.filter((call) => call.action === "list").at(-1)?.value,
  ).toEqual({ q: "第0条", page: 1, pageSize: 10 });
  expect(bodies()).toEqual(["第0条正文"]);
  const count = state.calls.length;
  await act(async () => setLanguage("en"));
  expect(state.calls).toHaveLength(count);
  expect(
    view.host.querySelector('[role="list"]')?.getAttribute("aria-label"),
  ).toBe("Memo conversation");
  state.failCopy = true;
  await click(button(view.host, "Copy: 第0条"));
  expect(errorToastText()).toContain("Copy failed");
  expect(errorToastText()).not.toContain("private clipboard error");
  state.failCopy = false;
  await click(button(view.host, "Copy: 第0条"));
  expect(state.calls.at(-1)?.action).toBe("copy");
});

test("编辑在输入框中保留旧标题，冲突保留草稿，删除仍需确认", async () => {
  const { source, state } = fake();
  state.failList = true;
  const view = await render(
    <MemosPage source={source} accountId="account-1" onSignIn={noAccess} />,
  );
  await settle();
  expect(view.host.textContent).toContain("暂时无法读取备忘录");
  state.failList = false;
  await click(button(view.host, "重试"));
  await click(button(view.host, "编辑：常用文本"));
  expect(document.body.querySelector('[role="dialog"]')).toBeNull();
  expect((field(view.host, "文本内容") as HTMLTextAreaElement).value).toBe(
    original.text,
  );
  await fill(view.host, "文本内容", "本机修改");
  state.records.set("account-1", [
    { ...original, version: 2, text: "别处修改" },
  ]);
  await submit(view.host);
  expect(errorToastText()).toContain("已在其他设备修改");
  expect((field(view.host, "文本内容") as HTMLTextAreaElement).value).toBe(
    "本机修改",
  );
  expect(
    state.calls.find((call) => call.action === "update")?.value,
  ).toMatchObject({ content: { title: original.title, text: "本机修改" } });
  await click(button(view.host, "取消"));
  await menu(view.host, "常用文本", "删除");
  await click(button(document.body, "取消"));
  expect(state.calls.some((call) => call.action === "remove")).toBe(false);
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
  await menu(view.host, "常用文本", "删除");
  const confirmation = document.body.querySelector<HTMLElement>(
    '[role="alertdialog"]',
  );
  if (!confirmation) throw new Error("delete confirmation missing");
  await click(button(confirmation, "删除"));
  expect(state.calls.find((call) => call.action === "remove")?.value).toEqual({
    id: original.id,
    version: 2,
  });
  expect(view.host.textContent).toContain("还没有备忘录");
});

test("Enter 发送，Shift+Enter 与输入法确认不会发送，连续提交只写入一次", async () => {
  const { source, state } = fake();
  const gate = Promise.withResolvers<Memo>();
  const create = source.create;
  source.create = async (...args) => {
    await create(...args);
    return gate.promise;
  };
  const view = await render(
    <MemosPage source={source} accountId="account-1" onSignIn={noAccess} />,
  );
  await settle();
  await fill(view.host, "文本内容", "候选词");
  const input = field(view.host, "文本内容");
  const enter = async (options: KeyboardEventInit = {}) => {
    const event = new KeyboardEvent("keydown", {
      key: "Enter",
      bubbles: true,
      cancelable: true,
      ...options,
    });
    await act(async () => {
      input.dispatchEvent(event);
    });
    await settle();
    return event;
  };
  await enter({ shiftKey: true });
  await enter({ isComposing: true });
  await enter({ keyCode: 229 });
  expect(state.calls.some((call) => call.action === "create")).toBe(false);
  await enter();
  await submit(view.host);
  expect(state.calls.filter((call) => call.action === "create")).toHaveLength(
    1,
  );
  await act(async () =>
    gate.resolve({
      ...original,
      id: "confirmed",
      title: "候选词",
      text: "候选词",
    }),
  );
});

test("完整正文读取失败可重试，绝不以摘要冒充正文", async () => {
  const { source } = fake();
  const get = source.get;
  let fail = true;
  source.get = async (...args) => {
    if (fail) throw new BridgeError("NETWORK", "private diagnostic");
    return get(...args);
  };
  const view = await render(
    <MemosPage source={source} accountId="account-1" onSignIn={noAccess} />,
  );
  await settle();
  expect(view.host.textContent).toContain("这条备忘录暂时无法读取");
  expect(view.host.textContent).not.toContain(original.text.slice(0, 200));
  fail = false;
  await click(button(view.host, "重试"));
  expect(
    view.host.querySelector('[data-slot="bubble-content"]')?.textContent,
  ).toBe(original.text);
});

test("账号卸载时取消列表与正文请求，迟到响应不能恢复私人内容", async () => {
  const { source } = fake();
  const gate = Promise.withResolvers<Memo>();
  let signal: AbortSignal | undefined;
  source.get = async (_id, incoming) => {
    signal = incoming;
    return gate.promise;
  };
  const view = await render(
    <MemosPage source={source} accountId="account-1" onSignIn={noAccess} />,
  );
  await settle();
  await cleanup();
  expect(signal?.aborted).toBe(true);
  await act(async () => gate.resolve(original));
  expect(document.body.textContent).not.toContain(original.text);
  expect(view.host.isConnected).toBe(false);
});
