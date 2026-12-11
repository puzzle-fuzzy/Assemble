import {
  type ContentResource,
  contentResources,
  subscribeContent,
} from "./content-changes";

interface Options {
  resources?: readonly ContentResource[];
  canRead?: () => boolean;
  failed?: () => boolean;
  retryDelay?: number;
}

/** 健康连接没有读取定时器。变化期间的旧读取取消，恢复可读后补齐；仅失败会退避重试。 */
export function observeContent(
  read: (signal: AbortSignal) => Promise<unknown>,
  options: Options = {},
) {
  let alive = true;
  let running = false;
  let dirty = false;
  let queued = false;
  let retryPending = false;
  let attempt = 0;
  let current: AbortController | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const canRead = () =>
    alive &&
    document.visibilityState !== "hidden" &&
    (options.canRead?.() ?? true);
  const clear = () => {
    clearTimeout(timer);
    timer = undefined;
  };
  const healthy = () => {
    clear();
    retryPending = false;
    attempt = 0;
  };
  function queue() {
    if (queued || !alive) return;
    queued = true;
    queueMicrotask(() => {
      queued = false;
      void refresh();
    });
  }
  function retry() {
    if (!alive || timer) return;
    retryPending = true;
    if (!canRead() || running) return;
    const delay = Math.min(
      (options.retryDelay ?? 1_000) * 2 ** Math.min(attempt++, 5),
      30_000,
    );
    timer = setTimeout(() => {
      timer = undefined;
      queue();
    }, delay);
  }
  async function refresh() {
    if (!canRead() || running || (!dirty && !retryPending)) return;
    clear();
    dirty = false;
    retryPending = false;
    const controller = new AbortController();
    current = controller;
    running = true;
    let failed = false;
    try {
      await read(controller.signal);
    } catch {
      failed = !controller.signal.aborted;
    } finally {
      running = false;
      if (current === controller) current = null;
      if (alive) {
        if (dirty) queue();
        else if (!controller.signal.aborted && (failed || options.failed?.()))
          retry();
        else if (!controller.signal.aborted) healthy();
      }
    }
  }
  function trigger() {
    if (!alive) return;
    healthy();
    dirty = true;
    current?.abort();
    queue();
  }
  function pause() {
    if (current) dirty = true;
    current?.abort();
    clear();
  }
  function resume() {
    if (dirty || retryPending) queue();
  }
  const visibility = () => {
    if (document.visibilityState === "hidden") pause();
    else trigger();
  };
  const release = subscribeContent(
    options.resources ?? contentResources,
    trigger,
  );
  document.addEventListener("visibilitychange", visibility);
  window.addEventListener("focus", trigger);
  window.addEventListener("online", trigger);
  const stop = () => {
    alive = false;
    current?.abort();
    clear();
    release();
    document.removeEventListener("visibilitychange", visibility);
    window.removeEventListener("focus", trigger);
    window.removeEventListener("online", trigger);
  };
  return Object.assign(stop, { trigger, pause, resume, retry, healthy });
}
