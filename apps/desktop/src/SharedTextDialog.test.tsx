import { afterEach, beforeEach, expect, test } from "bun:test";
import { setLanguage } from "@assemble/display";
import { act, useState } from "react";
import { App } from "./App";
import { BridgeError } from "./lib/bridge";
import {
  SHARED_TEXT_MAX_BYTES,
  type SharedText,
  type SharedTextBridge,
} from "./lib/shared-text";
import en from "./locales/shared-text.en.json";
import zh from "./locales/shared-text.zh-CN.json";
import { SharedTextEditor } from "./SharedTextDialog";
import { button, cleanup, click, render, settle } from "./test-support/dom";
import { ACCOUNT, FakeBridge, signedIn, snapshot } from "./test-support/fakes";

const realInterval = globalThis.setInterval;
const realClear = globalThis.clearInterval;
const intervals = new Map<number, () => void>();
let nextTimer = 0;
beforeEach(async () => {
  intervals.clear();
  globalThis.setInterval = ((callback: () => void, delay?: number) => {
    if (delay !== 1000) return realInterval(callback, delay);
    const id = --nextTimer;
    intervals.set(id, callback);
    return id;
  }) as unknown as typeof setInterval;
  globalThis.clearInterval = ((id: Parameters<typeof clearInterval>[0]) => {
    if (typeof id === "number" && intervals.delete(id)) return;
    realClear(id);
  }) as typeof clearInterval;
  await setLanguage("zh-CN");
});
afterEach(async () => {
  await cleanup();
  globalThis.setInterval = realInterval;
  globalThis.clearInterval = realClear;
  intervals.clear();
  await setLanguage("zh-CN");
});
async function tick() {
  await act(async () => {
    for (const run of [...intervals.values()]) run();
  });
  await settle();
}
async function until(condition: () => boolean) {
  const deadline = performance.now() + 5_000;
  while (!condition()) {
    if (performance.now() > deadline)
      throw new Error("shared text did not settle");
    await settle();
  }
}
function gate<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((accept) => {
    resolve = accept;
  });
  return { promise, resolve };
}
function area(host: HTMLElement) {
  const input = host.querySelector("textarea");
  if (!input) throw new Error("shared textarea missing");
  return input;
}
async function enter(host: HTMLElement, value: string) {
  const input = area(host);
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLTextAreaElement.prototype,
      "value",
    )?.set?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
class Store implements SharedTextBridge {
  value: SharedText = { text: "", version: 0 };
  puts: SharedText[] = [];
  gets = 0;
  offline = false;
  async get() {
    this.gets++;
    if (this.offline) throw new BridgeError("UNREACHABLE", "synthetic offline");
    return { ...this.value };
  }
  async put(input: SharedText) {
    this.puts.push({ ...input });
    if (this.offline) throw new BridgeError("UNREACHABLE", "synthetic offline");
    if (input.version !== this.value.version)
      throw new BridgeError("VERSION_CONFLICT", "synthetic CAS");
    if (input.text !== this.value.text)
      this.value = { text: input.text, version: input.version + 1 };
    return { ...this.value };
  }
}
async function mount(source: SharedTextBridge) {
  const result = await render(<SharedTextEditor source={source} active />);
  await until(() => !area(result.host).readOnly);
  return result;
}

test("two pages automatically share exact text and clears without send buttons", async () => {
  const store = new Store();
  const a = await mount(store);
  const b = await mount(store);
  const text = "  Windows → Mac\n中文😀\t\n";
  await enter(a.host, text);
  await until(() => store.value.text === text);
  expect(store.puts).toHaveLength(1);
  expect(area(b.host).value).toBe("");
  await tick();
  expect(area(b.host).value).toBe(text);
  await enter(b.host, "");
  await tick();
  expect(area(a.host).value).toBe("");
  expect(store.value.text).toBe("");
  expect(a.host.querySelectorAll("textarea")).toHaveLength(1);
  expect(a.host.querySelectorAll("button")).toHaveLength(0);
  expect(area(a.host).getAttribute("aria-describedby")).not.toBe(
    area(b.host).getAttribute("aria-describedby"),
  );
});

test("the first write is immediate, later edits coalesce and old receipts never replace the latest draft", async () => {
  const store = new Store();
  const ack = gate<SharedText>();
  let writes = 0;
  let activeWrites = 0;
  let maximum = 0;
  const source: SharedTextBridge = {
    get: () => store.get(),
    put: async (input) => {
      maximum = Math.max(maximum, ++activeWrites);
      try {
        const result = await store.put(input);
        return ++writes === 1 ? await ack.promise : result;
      } finally {
        activeWrites--;
      }
    },
  };
  const a = await mount(source);
  const b = await mount(store);
  await enter(a.host, "first");
  expect(store.puts.map((input) => input.text)).toEqual(["first"]);
  await enter(a.host, "middle");
  await enter(a.host, "latest draft");
  expect(store.puts).toHaveLength(1);
  await tick();
  expect(area(a.host).value).toBe("latest draft");
  expect(area(b.host).value).toBe("first");
  await act(async () => ack.resolve({ text: "first", version: 1 }));
  await until(() => store.value.text === "latest draft");
  expect(area(a.host).value).toBe("latest draft");
  expect(store.puts).toEqual([
    { text: "first", version: 0 },
    { text: "latest draft", version: 1 },
  ]);
  expect(maximum).toBe(1);
  await tick();
  expect(area(b.host).value).toBe("latest draft");
});

test("two editors with the same version preserve the losing draft until an explicit conflict choice", async () => {
  const store = new Store();
  const release = gate<void>();
  let first = true;
  const source: SharedTextBridge = {
    get: () => store.get(),
    put: async (input) => {
      if (first) {
        first = false;
        await release.promise;
      }
      return store.put(input);
    },
  };
  const a = await mount(source);
  const b = await mount(store);
  await enter(a.host, "mine");
  await enter(b.host, "other device");
  await act(async () => release.resolve());
  await until(() => a.host.textContent?.includes(zh.conflict) === true);
  expect(area(a.host).value).toBe("mine");
  expect(a.host.querySelector("pre")?.textContent).toBe("other device");
  expect(store.value.text).toBe("other device");
  await enter(a.host, "mine revised");
  expect(store.value.text).toBe("other device");
  await click(button(a.host, zh.keepMine));
  await until(() => store.value.text === "mine revised");
  await tick();
  expect(area(b.host).value).toBe("mine revised");
  expect(a.host.querySelector("pre")).toBeNull();
});

test("using the other text is an explicit local choice and does not write another version", async () => {
  const store = new Store();
  const a = await mount(store);
  store.value = { text: "new remote", version: 1 };
  await enter(a.host, "local draft");
  await until(() => a.host.textContent?.includes(zh.conflict) === true);
  const writes = store.puts.length;
  await click(button(a.host, zh.useOther));
  expect(area(a.host).value).toBe("new remote");
  expect(store.puts).toHaveLength(writes);
  expect(store.value.version).toBe(1);
});

test("a delayed poll cannot roll back a newer draft, acknowledgement or base version", async () => {
  const store = new Store();
  const old = gate<SharedText>();
  let reads = 0;
  const source: SharedTextBridge = {
    get: async () => (++reads === 2 ? old.promise : store.get()),
    put: (input) => store.put(input),
  };
  const a = await mount(source);
  await tick();
  await enter(a.host, "first newer edit");
  await act(async () => old.resolve({ text: "", version: 0 }));
  expect(area(a.host).value).toBe("first newer edit");
  await enter(a.host, "second edit");
  expect(store.puts.at(-1)).toEqual({ text: "second edit", version: 1 });
});

test.each(["UNREACHABLE", "VERSION_CONFLICT"])(
  "%s is reconciled by GET without overwriting text typed during confirmation",
  async (code) => {
    const store = new Store();
    const confirmed = gate<SharedText>();
    let lose = true;
    let reads = 0;
    const source: SharedTextBridge = {
      get: async () => (++reads === 2 ? confirmed.promise : store.get()),
      put: async (input) => {
        const value = await store.put(input);
        if (lose) {
          lose = false;
          throw new BridgeError(code, "uncertain receipt");
        }
        return value;
      },
    };
    const a = await mount(source);
    await enter(a.host, "accepted first");
    await until(() => reads === 2);
    await enter(a.host, "typed during confirmation");
    await act(async () =>
      confirmed.resolve({ text: "accepted first", version: 1 }),
    );
    await until(() => store.value.text === "typed during confirmation");
    expect(area(a.host).value).toBe("typed during confirmation");
    expect(store.puts).toHaveLength(2);
    expect(a.host.textContent).not.toContain(zh.conflict);
  },
);

test("temporary disconnection retries at polling pace and eventually shares the latest draft", async () => {
  const store = new Store();
  const a = await mount(store);
  const b = await mount(store);
  store.offline = true;
  await enter(a.host, "first offline edit");
  await until(() => a.host.textContent?.includes(zh.offlineDraft) === true);
  await enter(a.host, "latest offline edit");
  await tick();
  expect(store.puts).toHaveLength(1);
  expect(area(a.host).value).toBe("latest offline edit");
  store.offline = false;
  await tick();
  await until(() => store.value.text === "latest offline edit");
  await tick();
  expect(area(b.host).value).toBe("latest offline edit");
  expect(a.host.textContent).toContain(zh.synced);
});

test("UTF-8 limits retain the full paste and accept exactly 64 KiB without truncation", async () => {
  const store = new Store();
  const a = await mount(store);
  const tooLong = "😀".repeat(SHARED_TEXT_MAX_BYTES / 4 + 1);
  await enter(a.host, tooLong);
  expect(area(a.host).value).toBe(tooLong);
  expect(store.puts).toHaveLength(0);
  expect(a.host.textContent).toContain(zh.tooLong);
  await tick();
  expect(area(a.host).value).toBe(tooLong);
  const exact = `${"中".repeat(21845)}a`;
  expect(new TextEncoder().encode(exact)).toHaveLength(SHARED_TEXT_MAX_BYTES);
  await enter(a.host, exact);
  await until(() => store.value.text === exact);
  expect(store.puts).toHaveLength(1);
});

interface HarnessState {
  scope: string;
  active: boolean;
  source: SharedTextBridge;
}
function Harness({
  initial,
  register,
}: {
  initial: HarnessState;
  register: (replace: (value: HarnessState) => void) => void;
}) {
  const [state, setState] = useState(initial);
  register(setState);
  return (
    <SharedTextEditor
      key={state.scope}
      source={state.source}
      active={state.active}
    />
  );
}
test("hidden pages retain their unsaved draft, stop polling and resume in the same session", async () => {
  const store = new Store();
  let update: ((value: HarnessState) => void) | undefined;
  const initial = { scope: "a:device", active: true, source: store };
  const a = await render(
    <Harness
      initial={initial}
      register={(value) => {
        update = value;
      }}
    />,
  );
  await until(() => !area(a.host).readOnly);
  const draft = "x".repeat(SHARED_TEXT_MAX_BYTES + 1);
  await enter(a.host, draft);
  await act(async () => update?.({ ...initial, active: false }));
  const before = store.gets;
  await tick();
  expect(store.gets).toBe(before);
  expect(area(a.host).value).toBe(draft);
  await act(async () => update?.(initial));
  await until(() => store.gets > before);
  expect(area(a.host).value).toBe(draft);
});

test("account and device replacement ignores an old write receipt and never sends its queued edit to the new scope", async () => {
  const old = new Store();
  const next = new Store();
  next.value = { text: "new account only", version: 1 };
  const ack = gate<SharedText>();
  const oldSource: SharedTextBridge = {
    get: () => old.get(),
    put: async (input) => {
      await old.put(input);
      return ack.promise;
    },
  };
  let update: ((value: HarnessState) => void) | undefined;
  const a = await render(
    <Harness
      initial={{ scope: "a:device-a", active: true, source: oldSource }}
      register={(value) => {
        update = value;
      }}
    />,
  );
  await until(() => !area(a.host).readOnly);
  await enter(a.host, "old account first");
  await enter(a.host, "old account queued");
  await act(async () =>
    update?.({ scope: "b:device-b", active: true, source: next }),
  );
  await until(() => area(a.host).value === "new account only");
  await act(async () => ack.resolve({ text: "old account first", version: 1 }));
  await tick();
  expect(area(a.host).value).toBe("new account only");
  expect(old.puts).toHaveLength(1);
  expect(next.puts).toHaveLength(0);
});

test("English and Chinese statuses are paired and the visible editor has one accessible label", async () => {
  expect(Object.keys(zh).sort()).toEqual(Object.keys(en).sort());
  await setLanguage("en");
  const a = await mount(new Store());
  expect(area(a.host).getAttribute("aria-label")).toBe("Shared text");
  expect(a.host.textContent).toContain("Synced");
});

test("closing the dialog returns to the same page and preserves the same-session draft", async () => {
  const desktop = new FakeBridge(snapshot({ phase: "signedIn" }));
  const shared = new Store();
  const { host } = await render(
    <App bridge={desktop} sharedTextBridge={shared} />,
  );
  const dialog = () =>
    document.body.querySelector<HTMLElement>('[role="dialog"]');
  expect(host.querySelector('nav button[aria-haspopup="dialog"]')).toBeNull();
  await click(button(host, "云盘"));
  await settle();
  const trigger = button(host, "共享文本");
  expect(trigger?.getAttribute("aria-haspopup")).toBe("dialog");
  expect(shared.gets).toBe(0);
  await click(trigger);
  await until(() => dialog()?.querySelector("textarea")?.readOnly === false);
  const opened = dialog();
  if (!opened) throw new Error("缺少共享文本对话框");
  const draft = "待缩短".repeat(10_000);
  await enter(opened, draft);
  expect(
    host.querySelector('nav [aria-current="page"]')?.getAttribute("aria-label"),
  ).toBe("云盘");
  await click(button(opened, "关闭"));
  await until(() => dialog() === null && document.activeElement === trigger);
  const before = shared.gets;
  await tick();
  expect(shared.gets).toBe(before);
  await click(trigger);
  await until(() => dialog()?.querySelector("textarea")?.value === draft);
  await act(async () =>
    desktop.push({ ...desktop.current, session: { phase: "signedOut" } }),
  );
  await until(
    () => document.body.querySelector('[role="dialog"] textarea') === null,
  );
  expect(button(document.body, "使用浏览器登录")).toBeDefined();
  shared.value = { text: "new scope", version: 1 };
  await act(async () =>
    desktop.push({
      ...desktop.current,
      session: signedIn({ ...ACCOUNT, id: "another-account" }),
    }),
  );
  await settle();
  expect(dialog()).toBeNull();
  await click(button(host, "共享文本"));
  await until(() => dialog()?.querySelector("textarea")?.value === "new scope");
});

test("窄窗口菜单只保留云盘入口，共享文本从云盘打开，Escape 返回工具按钮", async () => {
  const shared = new Store();
  const { host } = await render(
    <App
      bridge={new FakeBridge(snapshot({ phase: "signedIn" }))}
      sharedTextBridge={shared}
    />,
  );
  const trigger = button(host, "打开功能菜单");
  if (!trigger) throw new Error("缺少窄窗口菜单");
  await act(async () => {
    trigger.focus();
    trigger.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
    );
  });
  expect(
    [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].some(
      (item) => item.textContent === "共享文本",
    ),
  ).toBe(false);
  const entry = [
    ...document.querySelectorAll<HTMLElement>('[role="menuitemradio"]'),
  ].find((item) => item.textContent === "云盘");
  await click(entry);
  await settle();
  const sharedTrigger = button(host, "共享文本");
  await click(sharedTrigger);
  const dialog = () =>
    document.body.querySelector<HTMLElement>('[role="dialog"]');
  await until(() => dialog()?.querySelector("textarea")?.readOnly === false);
  expect(document.querySelector('[role="menu"]')).toBeNull();
  await act(async () => {
    area(dialog() ?? document.body).dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
  });
  await until(
    () => dialog() === null && document.activeElement === sharedTrigger,
  );
});

test("signed-out desktop requires sign-in without reading or writing shared text", async () => {
  const shared = new Store();
  const { host } = await render(
    <App bridge={new FakeBridge(snapshot())} sharedTextBridge={shared} />,
  );
  expect(button(host, "共享文本")).toBeUndefined();
  const dialog = document.body.querySelector<HTMLElement>('[role="dialog"]');
  if (!dialog) throw new Error("缺少共享文本对话框");
  expect(button(dialog, "使用浏览器登录")).toBeDefined();
  expect(dialog.querySelector("textarea")).toBeNull();
  expect(shared.gets).toBe(0);
  expect(shared.puts).toHaveLength(0);
  expect(host.querySelector("#view-account")).toBeNull();
});
