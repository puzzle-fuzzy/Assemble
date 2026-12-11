import { afterEach, expect, test } from "bun:test";
import { setLanguage } from "@assemble/display";
import { act } from "react";
import {
  button,
  cleanup,
  click,
  errorToastText,
  fill,
  render,
  settle,
  text,
} from "../../desktop/src/test-support/dom";
import { App } from "./App";
import {
  type Api,
  ApiError,
  type Input,
  isPreview,
  isView,
  type Preview,
  type Start,
  type View,
} from "./lib/api";

const empty: View = {
  expiresAt: "2027-01-01T01:00:00Z",
  toolsAvailable: true,
  tasks: [],
};
const preview: Preview = {
  id: "a".repeat(32),
  kind: "hls",
  title: "资料 <script>.mp4",
  sourceHost: "example.test",
  variants: [{ id: "hd", width: 1920, height: 1080, bandwidth: null }],
};
function fake() {
  const inputs: Input[] = [],
    starts: Start[] = [];
  let update: ((view: View) => void) | null = null,
    fail: ((expired: boolean) => void) | null = null;
  const source: Api = {
    async session() {
      return empty;
    },
    async prepare(input) {
      inputs.push(input);
      return {
        ...preview,
        kind: input.kind,
        ...(input.kind === "magnet"
          ? {
              files: [
                { id: 3, name: "第一段.mp4", size: 2048 },
                { id: 8, name: "第二段.mp4", size: 4096 },
              ],
            }
          : {}),
      };
    },
    async start(input) {
      starts.push(input);
    },
    async action() {
      return empty;
    },
    subscribe(next, error) {
      update = next;
      fail = error;
      return () => {
        update = null;
        fail = null;
      };
    },
  };
  return {
    source,
    inputs,
    starts,
    emit(view: View) {
      update?.(view);
    },
    expired() {
      fail?.(true);
    },
  };
}
async function submit(host: HTMLElement) {
  await act(async () => {
    host.querySelector("form")?.requestSubmit();
  });
  await settle();
}
afterEach(async () => {
  await cleanup();
  await act(async () => setLanguage("zh-CN"));
});

test("四种来源免登录解析，M3U8 来源网页按需提交，不把链接放进 GET", async () => {
  const f = fake(),
    view = await render(<App source={f.source} />);
  expect(button(view.host, "登录")).toBeUndefined();
  expect(view.host.querySelector("form")?.method).toBe("post");
  for (const [kind, label, link] of [
    ["hls", "M3U8", "https://example.test/master.m3u8"],
    ["bilibili", "B 站", "https://www.bilibili.com/video/BV1test"],
    ["douyin", "抖音", "抖音分享 https://v.douyin.com/test/"],
    ["magnet", "磁力链接", "magnet:?xt=urn:btih:test"],
  ] as const) {
    await click(button(view.host, label));
    const input = view.host.querySelector<HTMLInputElement>("#download-url");
    if (!input) throw Error("input missing");
    await fill(
      view.host,
      kind === "hls"
        ? "M3U8 地址"
        : kind === "magnet"
          ? "磁力链接"
          : "视频链接",
      link,
    );
    if (kind === "hls")
      await fill(view.host, "来源网页（可选）", "https://example.test/watch");
    await submit(view.host);
    expect(f.inputs.at(-1)).toEqual({
      kind,
      url: link,
      ...(kind === "hls" ? { pageUrl: "https://example.test/watch" } : {}),
    });
    expect(text(view.host)).toContain("资料 <script>.mp4");
    expect(view.host.querySelector("script")).toBeNull();
  }
});

test("磁力文件可多选，空选择不创建任务，双击只提交一次并使用稳定请求标识", async () => {
  const f = fake(),
    view = await render(<App source={f.source} />);
  await click(button(view.host, "磁力链接"));
  await fill(view.host, "磁力链接", "magnet:?xt=urn:btih:test");
  await submit(view.host);
  await click(button(view.host, "取消全选"));
  await click(button(view.host, "开始下载"));
  expect(f.starts).toHaveLength(0);
  expect(text(view.host)).toContain("请至少选择一个文件");
  await click(button(view.host, "全选"));
  const pending = Promise.withResolvers<void>();
  f.source.start = async (input) => {
    f.starts.push(input);
    await pending.promise;
  };
  const start = button(view.host, "开始下载");
  await click(start);
  await click(start);
  expect(f.starts).toHaveLength(1);
  expect(f.starts[0].fileIds).toEqual([3, 8]);
  expect(f.starts[0].requestId).toMatch(/^[a-f0-9]{32}$/);
  await act(async () => pending.resolve());
});

test("实时任务更新保留输入，完成后提供本站附件链接，中英切换不翻译文件名", async () => {
  const f = fake(),
    view = await render(<App source={f.source} />);
  await fill(view.host, "M3U8 地址", "https://example.test/keep-draft");
  const task = {
    download: {
      id: "b".repeat(32),
      kind: "hls" as const,
      phase: "downloading" as const,
      title: "中文 <文件>.mp4",
      fileName: "中文文件.mp4",
      receivedBytes: 1024,
      totalBytes: 2048,
      bytesPerSecond: 512,
      errorCode: null,
      retryable: false,
    },
    files: [],
  };
  await act(async () => f.emit({ ...empty, tasks: [task] }));
  expect(
    view.host.querySelector<HTMLInputElement>("#download-url")?.value,
  ).toBe("https://example.test/keep-draft");
  expect(
    view.host
      .querySelector('[role="progressbar"]')
      ?.getAttribute("aria-valuenow"),
  ).toBe("50");
  await act(async () =>
    f.emit({
      ...empty,
      tasks: [
        {
          ...task,
          download: { ...task.download, phase: "completed" },
          files: [{ id: 0, name: "中文文件.mp4", size: 2048 }],
        },
      ],
    }),
  );
  const save = view.host.querySelector<HTMLAnchorElement>("a[download]");
  expect(save?.getAttribute("href")).toBe(
    `/v1/web-downloads/tasks/${"b".repeat(32)}/files/0`,
  );
  expect(save?.getAttribute("href")).not.toContain("token");
  await act(async () => setLanguage("en"));
  expect(text(view.host)).toContain("Save file");
  expect(text(view.host)).toContain("中文文件.mp4");
});

test("解析失败保留输入，只展示安全错误；会话过期后可直接重新开始", async () => {
  const f = fake();
  f.source.prepare = async () => {
    throw new ApiError("private-server-path");
  };
  const view = await render(<App source={f.source} />);
  await fill(view.host, "M3U8 地址", "https://example.test/retry");
  await submit(view.host);
  expect(errorToastText()).not.toContain("private-server-path");
  expect(
    view.host.querySelector<HTMLInputElement>("#download-url")?.value,
  ).toBe("https://example.test/retry");
  await act(async () => f.expired());
  expect(text(view.host)).toContain("本次下载会话已过期");
  await click(button(view.host, "开始新会话"));
  expect(text(view.host)).not.toContain("本次下载会话已过期");
  expect(button(view.host, "解析链接")?.disabled).toBe(false);
});

test("公开契约守卫拒绝坏状态和非安全数字", () => {
  expect(isView(empty)).toBe(true);
  expect(isPreview(preview)).toBe(true);
  expect(isView({ ...empty, expiresAt: "not a date" })).toBe(false);
  expect(
    isPreview({
      ...preview,
      variants: [{ id: "wrong", width: -1, height: null, bandwidth: null }],
    }),
  ).toBe(false);
});
