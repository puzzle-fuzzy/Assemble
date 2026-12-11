import { WEB_PAGES } from "./memo";

type HeadersEvent = typeof chrome.webRequest.onHeadersReceived;
type HeadersListener = Parameters<HeadersEvent["addListener"]>[0];

export interface NetworkPermissionsApi {
  permissions: Pick<
    typeof chrome.permissions,
    "contains" | "remove" | "onAdded" | "onRemoved"
  >;
  webRequest?: Pick<typeof chrome.webRequest, "onHeadersReceived">;
}

/** 视频检测 API 按需申请；已有授权时在顶层同步恢复监听，首条请求才能唤醒 worker。 */
export function observeNetworkPermissions(
  api: NetworkPermissionsApi,
  listener: HeadersListener,
): () => Promise<boolean> {
  let revision = 0;
  let latest = Promise.resolve(false);
  function stop() {
    const event = api.webRequest?.onHeadersReceived;
    if (event?.hasListener(listener)) event.removeListener(listener);
  }
  function start() {
    const event = api.webRequest?.onHeadersReceived;
    if (!event) return false;
    if (!event.hasListener(listener))
      event.addListener(
        listener,
        { urls: WEB_PAGES, types: ["media", "xmlhttprequest", "other"] },
        ["responseHeaders"],
      );
    return true;
  }
  function refresh(): Promise<boolean> {
    const started = ++revision;
    latest = (async (): Promise<boolean> => {
      try {
        const allowed = await api.permissions.contains({
          permissions: ["webRequest"],
          origins: WEB_PAGES,
        });
        // 撤权或重新授权期间的旧回执不能重新开启监听。
        if (started !== revision) return latest;
        if (!allowed) {
          stop();
          // 网站授权被撤销时同时收回可选 API，下一次启动也不会尝试无权限监听。
          const hasApi = await api.permissions.contains({
            permissions: ["webRequest"],
          });
          if (started !== revision) return latest;
          if (hasApi)
            await api.permissions.remove({ permissions: ["webRequest"] });
          return false;
        }
        return start();
      } catch {
        if (started !== revision) return latest;
        stop();
        return false;
      }
    })();
    return latest;
  }
  start();
  api.permissions.onAdded.addListener(() => void refresh());
  api.permissions.onRemoved.addListener(() => {
    revision++;
    stop();
    void refresh();
  });
  void refresh();
  return refresh;
}
