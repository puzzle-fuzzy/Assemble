import { MEMO_MENU_ID, memoFeedback, saveMemo, WEB_PAGES } from "./memo";
import { showMemoNotice } from "./memo-notice";
import { publicUrl } from "./protocol";

export function installMemoMenu() {
  chrome.contextMenus.remove(MEMO_MENU_ID, () => {
    // 首次安装没有旧菜单。只替换自己的菜单，其他菜单可以独立维护。
    void chrome.runtime.lastError;
    chrome.contextMenus.create(
      {
        id: MEMO_MENU_ID,
        title: chrome.i18n.getMessage("memoSave"),
        contexts: ["selection"],
        documentUrlPatterns: WEB_PAGES,
      },
      () => void chrome.runtime.lastError,
    );
  });
}

export function memoSelectionFrame(
  sender: chrome.runtime.MessageSender,
  extensionId: string,
) {
  return (
    sender.id === extensionId &&
    typeof sender.tab?.id === "number" &&
    sender.tab.id >= 0 &&
    sender.frameId === 0 &&
    Boolean(sender.url && publicUrl(sender.url))
  );
}

export function menuSelection(info: chrome.contextMenus.OnClickData) {
  if (
    info.menuItemId !== MEMO_MENU_ID ||
    !info.pageUrl ||
    !publicUrl(info.pageUrl) ||
    (info.frameUrl && !publicUrl(info.frameUrl)) ||
    info.editable !== false
  )
    return null;
  return info.selectionText ?? null;
}

export async function saveFromMenu(
  info: chrome.contextMenus.OnClickData,
  tab?: chrome.tabs.Tab,
) {
  if (info.menuItemId !== MEMO_MENU_ID || typeof tab?.id !== "number") return;
  const body = menuSelection(info);
  const reply =
    body === null
      ? ({ ok: false, code: "BROWSER_INVALID_REQUEST" } as const)
      : await saveMemo(chrome.runtime, crypto.randomUUID(), body);
  const tabId = tab.id;
  const message = memoFeedback(reply);
  try {
    await chrome.scripting.executeScript({
      target: { tabId, frameIds: [info.frameId ?? 0] },
      func: showMemoNotice,
      args: [message, reply.ok],
    });
    await Promise.all([
      chrome.action.setBadgeText({ tabId, text: "" }),
      chrome.action.setTitle({
        tabId,
        title: chrome.i18n.getMessage("extensionName"),
      }),
    ]);
  } catch {
    // 跨来源 iframe 或页面离开后，浏览器可能拒绝注入。图标仍提供固定提示。
    await Promise.allSettled([
      chrome.action.setBadgeText({ tabId, text: reply.ok ? "✓" : "!" }),
      chrome.action.setTitle({ tabId, title: message }),
    ]);
  }
}

export async function installMemoClippersInOpenTabs() {
  try {
    const tabs = await chrome.tabs.query({ url: WEB_PAGES });
    // 静态脚本负责之后的导航；安装、更新和浏览器启动时补齐已打开的网页。
    // 脚本自身防重，关闭或受限的标签不影响其他标签。
    await Promise.allSettled(
      tabs.flatMap((tab) =>
        typeof tab.id === "number"
          ? [
              chrome.scripting.executeScript({
                target: { tabId: tab.id },
                files: ["clipper.js"],
              }),
            ]
          : [],
      ),
    );
  } catch {
    // Chrome 的网站访问被限制时，待有权限的后续网页加载静态脚本。
  }
}
