import { afterEach, expect, spyOn, test } from "bun:test";
import { setLanguage } from "@assemble/display";
import { act, useState } from "react";
import { toast } from "sonner";
import { BridgeError } from "@/lib/bridge";
import { downloadError } from "@/lib/download-i18n";
import {
  type DownloadPreview,
  type DownloadTask,
  downloadProgress,
  isDownloadPreview,
  isDownloadsView,
} from "@/lib/downloads";
import {
  button,
  cleanup,
  click,
  render,
  settle,
  text,
  textField,
  typeInto,
} from "@/test-support/dom";
import { FakeBridge, snapshot } from "@/test-support/fakes";
import { navigateSettings, renderApp } from "@/test-support/render-app";
import { DownloadsPage } from "./DownloadsPage";

const restoreSpies: (() => void)[] = [];
function captureErrors() {
  const spy = spyOn(toast, "error").mockImplementation(() => "test-error");
  restoreSpies.push(() => spy.mockRestore());
  return spy;
}

afterEach(async () => {
  await cleanup();
  for (const restore of restoreSpies.splice(0)) restore();
  setLanguage("zh-CN");
});
function currentDialog() {
  const dialog = document.querySelector<HTMLElement>('[role="dialog"]');
  if (!dialog) throw new Error("download dialog missing");
  return dialog;
}
async function chooseMagnet(host: HTMLElement) {
  await click(button(host, "磁力链接"));
}

function task(overrides: Partial<DownloadTask> = {}): DownloadTask {
  return {
    id: "task-1",
    kind: "hls",
    title: "用户视频",
    fileName: "用户视频.mp4",
    sourceHost: "example.com",
    phase: "downloading",
    receivedBytes: 512,
    totalBytes: 1024,
    completedSegments: 1,
    totalSegments: 2,
    bytesPerSecond: 256,
    mediaSeconds: 0,
    durationSeconds: 10,
    errorCode: null,
    retryable: false,
    createdAt: "2026-12-11T01:00:00Z",
    ...overrides,
  };
}

function FocusDownloads({ source }: { source: FakeBridge }) {
  const [revision, setRevision] = useState(0);
  return (
    <>
      <button type="button" onClick={() => setRevision((value) => value + 1)}>
        定位失败任务
      </button>
      <DownloadsPage
        source={source}
        view={source.current.downloads}
        focusRequest={
          revision ? { id: "network-download-failed", revision } : null
        }
      />
    </>
  );
}

test("表单保持主体，活动与暂停留在页面，结束任务按需查看且草稿不丢失", async () => {
  const tasks = [
    task({ id: "active", fileName: "正在处理.mp4" }),
    task({
      id: "paused",
      fileName: "暂停资源",
      kind: "magnet",
      phase: "paused",
    }),
    task({ id: "completed", fileName: "已经完成.mp4", phase: "completed" }),
    task({
      id: "failed",
      fileName: "失败资源",
      phase: "failed",
      retryable: true,
    }),
    task({ id: "cancelled", fileName: "取消资源", phase: "cancelled" }),
    task({ id: "interrupted", fileName: "中断资源", phase: "interrupted" }),
  ];
  const source = new FakeBridge(snapshot({ phase: "signedIn" }));
  source.current.downloads.tasks = tasks;
  const view = await renderApp(source, "网络文件下载");
  const page = view.host.querySelector<HTMLElement>("#view-downloads");
  if (!page) throw new Error("download page missing");
  const input = textField(page);
  await typeInto(page, "https://example.com/待解析.m3u8");
  expect(text(page)).toContain("正在处理.mp4");
  expect(text(page)).toContain("暂停资源");
  expect(text(page)).not.toContain("已经完成.mp4");
  expect(text(page)).not.toContain("失败资源");
  expect(Boolean(document.querySelector('[role="dialog"]'))).toBe(false);
  const trigger = button(page, "历史记录");
  await click(trigger);
  const history = currentDialog();
  expect(history.dataset.slot).toBe("dialog-content");
  expect(text(history)).toContain("已经完成.mp4");
  expect(text(history)).toContain("失败资源");
  expect(text(history)).toContain("取消资源");
  expect(text(history)).toContain("中断资源");
  expect(text(history)).not.toContain("正在处理.mp4");
  expect(Boolean(history.querySelector("time"))).toBe(true);
  await click(button(history, "关闭"));
  await settle();
  expect(document.activeElement === trigger).toBe(true);
  expect(input.value).toBe("https://example.com/待解析.m3u8");
  await act(async () =>
    source.push({
      ...source.current,
      downloads: {
        ...source.current.downloads,
        tasks: tasks.map((item) =>
          item.id === "active" ? { ...item, phase: "completed" } : item,
        ),
      },
    }),
  );
  expect(text(page)).not.toContain("正在处理.mp4");
  expect(Boolean(document.querySelector('[role="dialog"]'))).toBe(false);
  expect(input.value).toContain("待解析");
});

test("历史记录保留打开、定位和重试，操作错误复用统一通知", async () => {
  const errors = captureErrors();
  const source = new FakeBridge(snapshot());
  const opened: string[] = [];
  const revealed: string[] = [];
  const retried: string[] = [];
  source.downloadOpen = async (id) => {
    opened.push(id);
    throw new BridgeError("DOWNLOAD_STORAGE", "private diagnostic");
  };
  source.downloadReveal = async (id) => {
    revealed.push(id);
  };
  source.downloadRetry = async (id) => {
    retried.push(id);
  };
  source.current.downloads.tasks = [
    task({ id: "saved", phase: "completed" }),
    task({ id: "retry", phase: "failed", retryable: true }),
  ];
  const view = await render(
    <DownloadsPage source={source} view={source.current.downloads} />,
  );
  await typeInto(view.host, "https://example.com/draft.m3u8");
  await click(button(view.host, "历史记录"));
  const history = currentDialog();
  await click(button(history, "打开视频"));
  expect(opened).toEqual(["saved"]);
  expect(errors.mock.calls.at(-1)?.[0]).toContain("无法保存文件");
  expect(errors.mock.calls.at(-1)?.[0]).not.toContain("private diagnostic");
  await click(button(history, "打开所在文件夹"));
  expect(revealed).toEqual(["saved"]);
  await click(button(history, "重试"));
  expect(retried).toEqual(["retry"]);
  expect(Boolean(document.querySelector('[role="dialog"]'))).toBe(false);
  expect(textField(view.host).value).toContain("draft.m3u8");
});

test("历史空态只在面板展示，同一失败通知可以反复打开并定位任务", async () => {
  const source = new FakeBridge(snapshot());
  const empty = await render(
    <DownloadsPage source={source} view={source.current.downloads} />,
  );
  expect(text(empty.host)).not.toContain("暂无下载记录");
  await click(button(empty.host, "历史记录"));
  expect(text(currentDialog())).toContain("暂无下载记录");
  await empty.unmount();
  source.current.downloads.tasks = [task({ id: "failed", phase: "failed" })];
  const view = await render(<FocusDownloads source={source} />);
  for (let index = 0; index < 2; index++) {
    await click(button(view.host, "定位失败任务"));
    await settle();
    expect(document.activeElement?.id).toBe("network-download-failed");
    expect(text(currentDialog())).toContain("下载失败");
    await click(button(currentDialog(), "关闭"));
    await settle();
    expect(Boolean(document.querySelector('[role="dialog"]'))).toBe(false);
  }
});

test("查看历史不会取消磁力解析，卸载才释放准备并忽略迟到结果", async () => {
  const source = new FakeBridge(snapshot());
  let resolve!: (value: DownloadPreview) => void;
  source.downloadPrepare = () =>
    new Promise((done) => {
      resolve = done;
    });
  const view = await render(
    <DownloadsPage source={source} view={source.current.downloads} />,
  );
  await chooseMagnet(view.host);
  await typeInto(view.host, `magnet:?xt=urn:btih:${"a".repeat(40)}`);
  await click(button(view.host, "解析地址"));
  await click(button(view.host, "历史记录"));
  await click(button(currentDialog(), "关闭"));
  expect(source.calls).not.toContain("downloadCancelPreparation");
  expect(button(view.host, "正在解析")?.disabled).toBe(true);
  await view.unmount();
  expect(
    source.calls.filter((call) => call === "downloadCancelPreparation"),
  ).toHaveLength(1);
  await act(async () => resolve(source.downloadPreview));
  expect(text(view.host)).not.toContain(source.downloadPreview.title);
});

test("磁力使用服务器，不显示本机网络开关", async () => {
  const source = new FakeBridge(snapshot());
  source.downloadPreview = {
    id: "p",
    kind: "magnet",
    title: "公开样本",
    sourceHost: "Assemble",
    durationSeconds: null,
    files: [{ id: 0, name: "sample.bin", size: 1 }],
    variants: [{ id: "magnet", width: null, height: null, bandwidth: null }],
  };
  const view = await render(
    <DownloadsPage
      source={source}
      view={{ ...source.current.downloads, directBtAvailable: true }}
    />,
  );
  const dialog = view.host;
  await chooseMagnet(dialog);
  expect(dialog.querySelector('[id$="-direct-bt"]')).toBeNull();
  expect(text(dialog)).toContain("服务器下载");
  await typeInto(dialog, `magnet:?xt=urn:btih:${"a".repeat(40)}`);
  await click(button(dialog, "解析地址"));
  expect(source.downloadInput?.magnetNetwork).toBeUndefined();
  expect(text(dialog)).toContain("服务器下载");
  await click(button(dialog, "开始下载"));
});

test("助手任务标记跟随语言，普通任务不增加标记", async () => {
  const source = new FakeBridge(snapshot());
  const task: DownloadTask = {
    id: "assistant-task",
    initiatedBy: "assistant",
    kind: "hls",
    title: "用户的中文视频 <film>",
    fileName: "用户的中文视频 <film>.mp4",
    sourceHost: "example.com",
    phase: "completed",
    receivedBytes: 1024,
    totalBytes: 1024,
    completedSegments: 1,
    totalSegments: 1,
    bytesPerSecond: 0,
    mediaSeconds: 10,
    durationSeconds: 10,
    errorCode: null,
    retryable: false,
    createdAt: "2026-11-27T01:00:00Z",
  };
  const downloads = { ...source.current.downloads, tasks: [task] };
  expect(isDownloadsView(downloads)).toBe(true);
  expect(
    isDownloadsView({
      ...downloads,
      tasks: [{ ...task, initiatedBy: "unknown" }],
    }),
  ).toBe(false);
  expect(isDownloadsView({ ...downloads, assistantAllowed: "false" })).toBe(
    false,
  );
  const view = await render(<DownloadsPage source={source} view={downloads} />);
  expect(text(view.host)).not.toContain(task.fileName);
  await click(button(view.host, "历史记录"));
  const dialog = currentDialog();
  expect(text(dialog)).toContain("由助手发起");
  expect(text(dialog)).not.toContain("已保存");
  expect(text(dialog)).not.toContain("资源 1 / 1");
  expect(text(dialog)).toContain("用户的中文视频 <film>.mp4");
  await act(async () => setLanguage("en"));
  expect(text(dialog)).toContain("Started by assistant");
  expect(text(dialog)).not.toContain("由助手发起");
  expect(dialog.querySelector("film")).toBeNull();
  await view.unmount();
  const normal = { ...task };
  delete normal.initiatedBy;
  const regular = await render(
    <DownloadsPage source={source} view={{ ...downloads, tasks: [normal] }} />,
  );
  await click(button(regular.host, "Download history"));
  expect(text(currentDialog())).not.toContain("Started by assistant");
});
test("下载表单直接展示，解析后选择画质并下载，无需新建弹窗", async () => {
  const source = new FakeBridge(snapshot());
  const view = await render(
    <DownloadsPage source={source} view={source.current.downloads} />,
  );
  expect(button(view.host, "解析地址")).toBeDefined();
  expect(button(view.host, "新建下载")).toBeUndefined();
  expect(text(view.host)).not.toContain("还没有下载任务");
  expect(text(view.host)).not.toContain("在浏览器完成登录");
  expect(document.querySelector('[role="dialog"]')).toBeNull();
  const dialog = view.host;
  const input = textField(dialog);
  await typeInto(dialog, "https://example.com/a.m3u8?signature=private");
  await click(button(dialog, "解析地址"));
  await settle();
  expect(source.downloadInput?.url).toContain("signature=private");
  expect(input.value).toBe("");
  await click(button(dialog, "开始下载"));
  expect(source.calls).toContain("downloadStart");
  expect(button(view.host, "解析地址")).toBeDefined();
  expect(document.activeElement === input).toBe(true);
  expect(document.querySelector('[role="dialog"]')).toBeNull();
});

test("空链接提交后聚焦输入并显示关联错误，输入时清理错误", async () => {
  const source = new FakeBridge(snapshot());
  const view = await render(
    <DownloadsPage source={source} view={source.current.downloads} />,
  );
  const input = textField(view.host);
  await click(button(view.host, "解析地址"));
  expect(document.activeElement === input).toBe(true);
  expect(input.getAttribute("aria-invalid")).toBe("true");
  const errorId = input.getAttribute("aria-describedby");
  expect(
    errorId ? document.getElementById(errorId)?.getAttribute("role") : null,
  ).toBe("alert");
  expect(source.calls).not.toContain("downloadPrepare");
  await typeInto(view.host, "https://example.com/video.m3u8");
  expect(input.getAttribute("aria-invalid")).toBe("false");
  expect(input.hasAttribute("aria-describedby")).toBe(false);
});
test("英文错误只显示本地文案，切换语言保留输入与用户内容", async () => {
  const errors = captureErrors();
  const source = new FakeBridge(snapshot());
  source.failWith = new BridgeError(
    "DOWNLOAD_NETWORK",
    "Rust: secret diagnostic",
  );
  const view = await render(
    <DownloadsPage source={source} view={source.current.downloads} />,
  );
  const dialog = view.host;
  const input = textField(dialog);
  await typeInto(dialog, "https://example.com/中文.m3u8");
  await click(button(dialog, "解析地址"));
  await settle();
  expect(errors.mock.calls.at(-1)?.[0]).toContain("网络连接失败");
  await act(async () => {
    setLanguage("en");
  });
  await settle();
  expect(errors.mock.calls.at(-1)?.[0]).toContain(
    "The network connection failed",
  );
  expect(errors.mock.calls.at(-1)?.[0]).not.toContain("secret diagnostic");
  expect(input.value).toContain("中文");
  expect(downloadError("Rust-private-detail")).toBe(
    "The operation did not complete. Try again.",
  );
});
test("选择本地 M3U8 先直接读取，缺少链接时再提示并复用同一个地址框", async () => {
  const source = new FakeBridge(snapshot());
  const imported: (string | null)[] = [];
  source.downloadImportHls = async (link) => {
    imported.push(link);
    if (!link)
      throw new BridgeError("DOWNLOAD_INVALID_SOURCE", "Rust: private detail");
    return source.downloadPreview;
  };
  const view = await render(
    <DownloadsPage source={source} view={source.current.downloads} />,
  );
  const dialog = view.host;
  const input = textField(dialog);
  expect(dialog.querySelectorAll("input")).toHaveLength(2);
  expect(text(dialog)).toContain("M3U8 下载链接");
  expect(text(dialog)).not.toContain("原始地址");
  expect(text(dialog)).not.toContain("相对分片");
  expect(dialog.querySelector('[role="alert"]')).toBeNull();
  await click(button(dialog, "选择 M3U8 文件"));
  await settle();
  expect(imported).toEqual([null]);
  expect(text(dialog)).toContain("粘贴下载该 M3U8 文件的链接");
  expect(text(dialog)).toContain("浏览器插件");
  expect(text(dialog)).not.toContain("private detail");
  expect(input.getAttribute("aria-invalid")).toBe("true");
  expect(
    document
      .getElementById(input.getAttribute("aria-describedby") ?? "")
      ?.getAttribute("role"),
  ).toBe("alert");
  expect(document.activeElement === input).toBe(true);
  await act(async () => setLanguage("en"));
  expect(text(dialog)).toContain("link used to download the M3U8 file");
  await typeInto(dialog, "  https://example.com/中文/index.m3u8  ");
  expect(dialog.querySelector('[role="alert"]')).toBeNull();
  expect(input.getAttribute("aria-invalid")).toBe("false");
  expect(input.hasAttribute("aria-describedby")).toBe(false);
  await click(button(dialog, "Choose M3U8 file"));
  expect(imported).toEqual([null, "https://example.com/中文/index.m3u8"]);
  expect(text(dialog)).toContain("Start download");
});

test("本地文件已有完整链接时直接解析，不额外索要下载地址", async () => {
  const source = new FakeBridge(snapshot());
  let received: string | null | undefined;
  source.downloadImportHls = async (link) => {
    received = link;
    return source.downloadPreview;
  };
  const view = await render(
    <DownloadsPage source={source} view={source.current.downloads} />,
  );
  const dialog = view.host;
  await click(button(dialog, "选择 M3U8 文件"));
  expect(received).toBeNull();
  expect(text(dialog)).toContain("开始下载");
  expect(dialog.querySelector('[role="alert"]')).toBeNull();
});
test("浏览器的新任务定位到下载页，普通进度更新不抢导航", async () => {
  const source = new FakeBridge(snapshot({ phase: "signedIn" }));
  const view = await renderApp(source);
  await act(async () => {
    source.push(
      snapshot({
        phase: "signedIn",
        downloads: { ...source.current.downloads, browserTaskId: "browser-1" },
      }),
    );
  });
  await settle();
  expect(document.title).toBe("网络文件下载 · Assemble");
  await navigateSettings(view.host);
  await act(async () => {
    source.push({ ...source.current });
  });
  await settle();
  expect(document.title).toBe("设置 · Assemble");
  await act(async () => {
    source.push(
      snapshot({
        phase: "signedIn",
        downloads: { ...source.current.downloads, browserTaskId: "browser-2" },
      }),
    );
  });
  await settle();
  expect(document.title).toBe("网络文件下载 · Assemble");
});

test("未知长度保持不定进度，下载和合并只使用真实计数", () => {
  const task = {
    phase: "downloading",
    totalSegments: null,
    totalBytes: null,
    mediaSeconds: null,
    durationSeconds: null,
    receivedBytes: 50,
    completedSegments: 2,
  } as DownloadTask;
  expect(downloadProgress(task)).toBeNull();
  expect(downloadProgress({ ...task, totalSegments: 8 })).toBe(25);
  expect(
    downloadProgress({
      ...task,
      phase: "muxing",
      durationSeconds: 10,
      mediaSeconds: 3,
    }),
  ).toBe(30);
  expect(downloadProgress({ ...task, phase: "verifying" })).toBeNull();
});

test("磁力文件选择不依赖 FFmpeg，开始只提交选中的文件标识", async () => {
  const source = new FakeBridge(snapshot());
  source.current.downloads.toolsAvailable = false;
  source.downloadPreview = {
    id: "magnet-preview",
    kind: "magnet",
    title: "公开资料",
    sourceHost: "BitTorrent",
    durationSeconds: null,
    variants: [{ id: "magnet", width: null, height: null, bandwidth: null }],
    files: [
      { id: 0, name: "目录/视频.bin", size: 1024 },
      { id: 2, name: "说明.txt", size: 10 },
    ],
  };
  let selection: number[] | undefined;
  source.downloadStart = async (_id, _variant, ids) => {
    selection = ids;
    return "task";
  };
  const view = await render(
    <DownloadsPage source={source} view={source.current.downloads} />,
  );
  const dialog = view.host;
  await chooseMagnet(dialog);
  expect(text(dialog)).toContain("上传限速 256 KiB/秒");
  await typeInto(dialog, `magnet:?xt=urn:btih:${"a".repeat(40)}`);
  await click(button(dialog, "解析地址"));
  expect(source.downloadInput?.kind).toBe("magnet");
  expect(dialog.querySelectorAll('[role="checkbox"]')).toHaveLength(2);
  await click(button(dialog, "取消全选"));
  expect(button(dialog, "开始下载")?.disabled).toBe(true);
  const checkbox = dialog.querySelector<HTMLElement>('[role="checkbox"]');
  await click(checkbox ?? undefined);
  expect(button(dialog, "开始下载")?.disabled).toBe(false);
  await click(button(dialog, "开始下载"));
  expect(selection).toEqual([0]);
});

test("四项分段单选切换到 B 站，解析和开始沿用真实桥接契约", async () => {
  const source = new FakeBridge(snapshot());
  let started: string[] = [];
  source.downloadStart = async (id, variant) => {
    started = [id, variant];
    return "bilibili-task";
  };
  source.downloadPreview = {
    id: "bilibili-preview",
    kind: "bilibili",
    title: "公开测试视频 P2",
    sourceHost: "bilibili.com",
    durationSeconds: 20,
    variants: [{ id: "v0", width: null, height: 720, bandwidth: null }],
  };
  expect(isDownloadPreview(source.downloadPreview)).toBe(true);
  expect(
    isDownloadsView({
      ...source.current.downloads,
      tasks: [task({ kind: "bilibili" })],
    }),
  ).toBe(true);
  const view = await render(
    <DownloadsPage source={source} view={source.current.downloads} />,
  );
  const choices = view.host.querySelector('[role="radiogroup"]');
  expect(choices?.querySelectorAll('[role="radio"]')).toHaveLength(4);
  await click(button(view.host, "B 站"));
  expect(button(view.host, "B 站")?.getAttribute("aria-checked")).toBe("true");
  expect(text(view.host)).toContain("B 站视频链接或分享文字");
  expect(text(view.host)).not.toContain("来源网页");
  await typeInto(view.host, "https://www.bilibili.com/video/BV1xx411c7mD?p=2");
  await click(button(view.host, "解析地址"));
  expect(source.downloadInput).toEqual({
    kind: "bilibili",
    url: "https://www.bilibili.com/video/BV1xx411c7mD?p=2",
    pageUrl: null,
  });
  expect(text(view.host)).toContain("720p");
  await click(button(view.host, "开始下载"));
  expect(started).toEqual(["bilibili-preview", "v0"]);
  setLanguage("en");
  await settle();
  expect(text(view.host)).toContain("Bilibili");
});
