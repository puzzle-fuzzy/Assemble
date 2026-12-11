import { expect, mock, test } from "bun:test";
import {
  isMemoSelection,
  MEMO_MENU_ID,
  saveMemo,
  selectionError,
} from "./memo";
import { memoSelectionFrame, menuSelection } from "./memo-background";
import { NATIVE_HOST } from "./protocol";

const requestId = "6583d056-3d2f-4190-a06f-093ec36fbbdf";
const publicPage = "https://example.test/page?private_token=fixture";
const body = " 第一行\n第二行  🌿\n";
const success = { version: 1, ok: true, errorCode: null, taskId: null };

function runtime(send: (host: string, message: unknown) => Promise<unknown>) {
  return { sendNativeMessage: send as typeof chrome.runtime.sendNativeMessage };
}

test("只转交原样正文和请求标识，不转交网址、网页标题和下载数据", async () => {
  const send = mock(async (_host: string, _message: unknown) => success);
  expect(await saveMemo(runtime(send), requestId, body)).toEqual({ ok: true });
  expect(send.mock.calls).toEqual([
    [NATIVE_HOST, { type: "saveMemo", input: { requestId, body } }],
  ]);
});

test("空选区、超过 UTF-16 和 JSON 字节边界的选区从不提交", async () => {
  const send = mock(async () => success);
  for (const content of ["🌿".repeat(50_001), "\u0000".repeat(100_000)]) {
    expect(await saveMemo(runtime(send), requestId, content)).toEqual({
      ok: false,
      code: "BROWSER_MEMO_TOO_LONG",
    });
  }
  expect(await saveMemo(runtime(send), requestId, " \n \t")).toEqual({
    ok: false,
    code: "BROWSER_INVALID_REQUEST",
  });
  expect(send).not.toHaveBeenCalled();
  expect(selectionError(requestId, "🌿".repeat(50_000))).toBeNull();
});

test("回执只接受无下载任务的成功与已知错误分类", async () => {
  for (const code of [
    "UNAUTHORIZED",
    "CANCELLED",
    "BROWSER_MEMO_UNAVAILABLE",
    "BROWSER_KEYCHAIN_UNAVAILABLE",
  ]) {
    const send = async () => ({ ...success, ok: false, errorCode: code });
    expect(await saveMemo(runtime(send), requestId, body)).toEqual({
      ok: false,
      code,
    });
  }
  const unknown = async () => ({
    ...success,
    ok: false,
    errorCode: "private diagnostic data",
  });
  expect(await saveMemo(runtime(unknown), requestId, body)).toEqual({
    ok: false,
    code: "BROWSER_MEMO_SAVE_FAILED",
  });
  const unrelated = async () => ({ ...success, taskId: "download-task" });
  expect(await saveMemo(runtime(unrelated), requestId, body)).toEqual({
    ok: false,
    code: "BROWSER_MEMO_UNAVAILABLE",
  });
});

test("选区桥只允许来自自己的网页顶层脚本，右键只读浏览器提供的非编辑选区", () => {
  const sender = {
    id: "installed-extension",
    url: publicPage,
    frameId: 0,
    tab: { id: 5 } as chrome.tabs.Tab,
  };
  expect(memoSelectionFrame(sender, "installed-extension")).toBeTrue();
  expect(memoSelectionFrame(sender, "different-extension")).toBeFalse();
  expect(memoSelectionFrame({ ...sender, frameId: 1 }, sender.id)).toBeFalse();
  expect(
    memoSelectionFrame({ ...sender, url: "chrome://settings" }, sender.id),
  ).toBeFalse();
  expect(
    memoSelectionFrame({ ...sender, tab: undefined }, sender.id),
  ).toBeFalse();
  const selection = { type: "saveMemoSelection", requestId, body };
  expect(isMemoSelection(selection)).toBeTrue();
  expect(isMemoSelection({ ...selection, pageUrl: publicPage })).toBeFalse();
  expect(isMemoSelection({ ...selection, requestId: "invalid" })).toBeFalse();

  const menu = {
    menuItemId: MEMO_MENU_ID,
    pageUrl: publicPage,
    selectionText: body,
    editable: false,
  };
  expect(menuSelection(menu)).toBe(body);
  expect(menuSelection({ ...menu, editable: true })).toBeNull();
  expect(menuSelection({ ...menu, frameUrl: "file:///tmp/page" })).toBeNull();
  expect(menuSelection({ ...menu, menuItemId: "unrelated" })).toBeNull();
});
