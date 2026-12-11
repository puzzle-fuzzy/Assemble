import { afterEach, expect, test } from "bun:test";
import { setLanguage } from "@assemble/display";
import { act, StrictMode } from "react";
import { LocalSitesPage } from "@/LocalSitesPage";
import {
  isLocalSite,
  isLocalSites,
  type LocalSite,
  type LocalSitesBridge,
} from "@/lib/local-sites";
import {
  button,
  cleanup,
  click,
  errorToastText,
  press,
  render,
  settle,
  text,
} from "@/test-support/dom";
import contract from "../contract/local-sites.json";

const sites: LocalSite[] = contract.sites;
const parent = sites[0];
const child = sites[1];
if (!parent || !child) throw new Error("FIXTURE_MISSING");

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((yes, no) => {
    resolve = yes;
    reject = no;
  });
  return { promise, resolve, reject };
}

function fake(initial: LocalSite[] = sites) {
  const state = {
    items: structuredClone(initial),
    changed: () => {},
    releases: 0,
    calls: [] as string[],
  };
  const source: LocalSitesBridge = {
    list: async () => {
      state.calls.push("list");
      return structuredClone(state.items);
    },
    chooseAndStart: async () => {
      state.calls.push("choose");
      return null;
    },
    stop: async (id) => {
      state.calls.push(`stop:${id}`);
      state.items = state.items.filter((item) => item.id !== id);
    },
    open: async (id) => {
      state.calls.push(`open:${id}`);
    },
    copy: async (id) => {
      state.calls.push(`copy:${id}`);
    },
    subscribe: async (changed) => {
      state.changed = changed;
      return () => {
        state.releases++;
      };
    },
  };
  return { source, state };
}

const stopLabel = (site: LocalSite) => `停止 ${site.name}（端口 ${site.port}）`;

afterEach(async () => {
  await cleanup();
  await setLanguage("zh-CN");
});

test("共享契约只带目录名、端口及本机地址，拒绝路径和畸形地址", () => {
  expect(isLocalSites(contract.sites)).toBe(true);
  expect(isLocalSite({ ...parent, rootPath: "/Users/private/site" })).toBe(
    false,
  );
  for (const url of [
    `https://192.168.1.10:${parent.port}/`,
    `http://example.com:${parent.port}/`,
    `http://192.168.1.10:${parent.port + 1}/`,
    `http://secret@192.168.1.10:${parent.port}/`,
    `http://192.168.1.10:${parent.port}/?token=secret`,
    `http://192.168.1.10:${parent.port}/folder/`,
  ])
    expect(isLocalSite({ ...parent, urls: [url] }), url).toBe(false);
  expect(isLocalSites([parent, { ...child, id: parent.id }])).toBe(false);
  expect(isLocalSites([parent, { ...child, port: parent.port }])).toBe(false);
  expect(isLocalSite({ ...parent, port: 65536 })).toBe(false);
  expect(isLocalSite({ ...parent, startedAt: "not a date" })).toBe(false);
});

test("无需登录列出父子服务、运行数量和各自端口，支持打开、复制及逐条停止", async () => {
  const f = fake();
  const { host } = await render(<LocalSitesPage source={f.source} />);
  await settle();
  expect(text(host)).toContain("正在运行 2 个服务");
  for (const site of sites) {
    expect(text(host)).toContain(site.name);
    expect(text(host)).toContain(String(site.port));
    for (const url of site.urls) expect(text(host)).toContain(url);
  }
  expect(host.textContent).not.toContain("登录后");
  await click(button(host, `打开 ${parent.name}（端口 ${parent.port}）`));
  await click(button(host, `复制 ${child.name}（端口 ${child.port}）的地址`));
  expect(f.state.calls).toContain(`open:${parent.id}`);
  expect(f.state.calls).toContain(`copy:${child.id}`);
  expect(text(host)).toContain("访问地址已复制。");
  await click(button(host, stopLabel(parent)));
  expect(f.state.calls).toContain(`stop:${parent.id}`);
  expect(text(host)).toContain("正在运行 1 个服务");
  expect(text(host)).not.toContain(parent.name);
  expect(text(host)).toContain(child.name);
  expect(text(host)).toContain(String(child.port));
});

test("选择器取消不改变名单，重复同一根目录不增加服务，子目录可独立添加", async () => {
  const f = fake([parent]);
  const { host } = await render(<LocalSitesPage source={f.source} />);
  await settle();
  await click(button(host, "选择文件夹并开启"));
  expect(text(host)).toContain("正在运行 1 个服务");
  expect(errorToastText()).toBe("");
  f.source.chooseAndStart = async () => parent;
  await click(button(host, "选择文件夹并开启"));
  expect(text(host)).toContain("正在运行 1 个服务");
  f.source.chooseAndStart = async () => {
    f.state.items.push(child);
    return child;
  };
  await click(button(host, "选择文件夹并开启"));
  expect(text(host)).toContain("正在运行 2 个服务");
  expect(text(host)).toContain(child.name);
});

test("右键启动变更事件刷新名单，读取失败保留已有名单和数量，返回页面后自动恢复", async () => {
  const f = fake([parent]);
  const { host } = await render(<LocalSitesPage source={f.source} />);
  await settle();
  f.state.items.push(child);
  await act(async () => f.state.changed());
  await settle();
  expect(text(host)).toContain("正在运行 2 个服务");
  const read = f.source.list;
  f.source.list = async () => {
    throw new Error("private error detail");
  };
  await act(async () => f.state.changed());
  await settle();
  expect(errorToastText()).toContain("无法读取服务列表");
  expect(text(host)).toContain("正在运行 2 个服务");
  expect(text(host)).toContain(child.name);
  expect(errorToastText()).not.toContain("private error detail");
  f.source.list = read;
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
  expect(errorToastText()).toBe("");
});

test("首次读取失败不冒称零个服务，订阅失败时仍能自动读取", async () => {
  const f = fake();
  f.source.list = async () => {
    throw new Error("offline");
  };
  f.source.subscribe = async () => {
    throw new Error("no events");
  };
  const { host } = await render(<LocalSitesPage source={f.source} />);
  await settle();
  expect(errorToastText()).toContain("无法读取服务列表");
  expect(text(host)).not.toContain("正在运行 0 个服务");
  f.source.list = async () => sites;
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
  expect(text(host)).toContain("正在运行 2 个服务");
  expect(errorToastText()).toBe("");
  expect(button(host, "刷新")).toBeUndefined();
});

test("停止期间忽略旧名单，较晚的读取不会把服务恢复到界面", async () => {
  const f = fake();
  const { host } = await render(<LocalSitesPage source={f.source} />);
  await settle();
  const oldRead = deferred<LocalSite[]>();
  let delayed = true;
  f.source.list = async () =>
    delayed ? oldRead.promise : structuredClone(f.state.items);
  await act(async () => f.state.changed());
  await click(button(host, stopLabel(parent)));
  expect(text(host)).not.toContain(parent.name);
  delayed = false;
  await act(async () => oldRead.resolve(sites));
  await settle();
  expect(text(host)).not.toContain(parent.name);
  expect(text(host)).toContain("正在运行 1 个服务");
});

test("一个服务操作中不重复提交，其他服务仍能独立关闭；失败不隐藏仍在运行的服务", async () => {
  const f = fake();
  const { host } = await render(<LocalSitesPage source={f.source} />);
  await settle();
  const stopping = deferred<void>();
  const stop = f.source.stop;
  f.source.stop = async (id) => {
    if (id === parent.id) {
      f.state.calls.push(`pending:${id}`);
      return stopping.promise;
    }
    return stop(id);
  };
  await press(button(host, stopLabel(parent)));
  expect(button(host, stopLabel(parent))?.disabled).toBe(true);
  await press(button(host, stopLabel(parent)));
  await click(button(host, stopLabel(child)));
  expect(
    f.state.calls.filter((call) => call === `pending:${parent.id}`),
  ).toHaveLength(1);
  expect(text(host)).not.toContain(child.name);
  await act(async () =>
    stopping.reject({
      code: "LOCAL_SITES_STOP_FAILED",
      message: "/Users/private/site",
    }),
  );
  await settle();
  expect(errorToastText()).toContain("静态服务未能停止");
  expect(text(host)).toContain(parent.name);
  expect(errorToastText()).not.toContain("/Users/private");
  expect(button(host, stopLabel(parent))?.disabled).toBe(false);
});

test("异步订阅注册期间的变化会补读；卸载与 StrictMode 清理晚到的订阅", async () => {
  const f = fake([]);
  const subscribed = deferred<() => void>();
  f.source.subscribe = async () => subscribed.promise;
  const { host } = await render(<LocalSitesPage source={f.source} />);
  await settle();
  expect(text(host)).toContain("正在运行 0 个服务");
  f.state.items = [parent];
  await act(async () =>
    subscribed.resolve(() => {
      f.state.releases++;
    }),
  );
  await settle();
  expect(text(host)).toContain("正在运行 1 个服务");
  await cleanup();
  expect(f.state.releases).toBe(1);

  const later = deferred<() => void>();
  const g = fake();
  g.source.subscribe = async () => later.promise;
  await render(
    <StrictMode>
      <LocalSitesPage source={g.source} />
    </StrictMode>,
  );
  await cleanup();
  await act(async () =>
    later.resolve(() => {
      g.state.releases++;
    }),
  );
  expect(g.state.releases).toBe(2);
});

test("语言切换更新页面、操作标签与复数数量，同名文件夹按端口区分", async () => {
  const f = fake([parent, { ...child, name: parent.name }]);
  const { host } = await render(<LocalSitesPage source={f.source} />);
  await settle();
  expect(button(host, stopLabel(parent))).toBeDefined();
  expect(
    button(host, stopLabel({ ...child, name: parent.name })),
  ).toBeDefined();
  await act(async () => setLanguage("en"));
  expect(text(host)).toContain("2 services running");
  expect(text(host)).toContain("Choose a folder and start");
  expect(
    button(host, `Stop ${parent.name} (port ${parent.port})`),
  ).toBeDefined();
  f.state.items = [parent];
  await act(async () => f.state.changed());
  await settle();
  expect(text(host)).toContain("1 service running");
  expect(text(host)).not.toContain("1 services running");
});
