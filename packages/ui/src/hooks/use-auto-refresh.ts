import { useEffect, useRef } from "react";

export const AUTO_REFRESH_INTERVAL = 5_000;

/** 页面隐藏时停止对账；返回页面、网络恢复时立即补齐，慢请求不会叠加。 */
export function observeAutoRefresh(
  read: (signal: AbortSignal) => Promise<unknown>,
  interval = AUTO_REFRESH_INTERVAL,
  immediate = false,
) {
  const lifetime = new AbortController();
  let timer: ReturnType<typeof setTimeout> | undefined;
  let running = false;
  const clear = () => {
    clearTimeout(timer);
    timer = undefined;
  };
  const schedule = () => {
    clear();
    if (!lifetime.signal.aborted && document.visibilityState !== "hidden")
      timer = setTimeout(() => void refresh(), interval);
  };
  async function refresh() {
    clear();
    if (lifetime.signal.aborted || document.visibilityState === "hidden")
      return;
    if (running) {
      return;
    }
    running = true;
    try {
      await read(lifetime.signal);
    } catch {
      // 读取方保留旧内容并呈现业务错误；这里负责继续自动重试。
    } finally {
      running = false;
      schedule();
    }
  }
  const visible = () => {
    if (document.visibilityState === "hidden") clear();
    else void refresh();
  };
  document.addEventListener("visibilitychange", visible);
  window.addEventListener("focus", visible);
  window.addEventListener("online", visible);
  if (immediate) void refresh();
  else schedule();
  return () => {
    lifetime.abort();
    clear();
    document.removeEventListener("visibilitychange", visible);
    window.removeEventListener("focus", visible);
    window.removeEventListener("online", visible);
  };
}

/** 首次读取仍由业务负责；账户、查询或面板切换会取消旧对账。 */
export function useAutoRefresh(
  read: (signal: AbortSignal) => Promise<unknown>,
  {
    enabled = true,
    scope,
    identity,
    active = true,
  }: {
    enabled?: boolean;
    scope?: unknown;
    identity?: unknown;
    active?: boolean;
  } = {},
) {
  const latest = useRef(read);
  latest.current = read;
  const wasActive = useRef(active);
  useEffect(() => {
    void scope;
    void identity;
    const resumed = active && !wasActive.current;
    wasActive.current = active;
    if (enabled && active)
      return observeAutoRefresh(
        (signal) => latest.current(signal),
        AUTO_REFRESH_INTERVAL,
        resumed,
      );
  }, [enabled, scope, identity, active]);
}
