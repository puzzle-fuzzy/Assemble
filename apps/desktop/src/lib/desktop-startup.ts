import { BridgeError } from "./bridge";

/** Tauri IPC 不接收 AbortSignal；这里只结束等待，迟到的监听由调用方显式释放。 */
export function desktopStartup<T>(
  operation: Promise<T>,
  signal: AbortSignal,
  timeout: number,
) {
  return new Promise<T>((resolve, reject) => {
    const cleanup = () => {
      clearTimeout(timer);
      signal.removeEventListener("abort", cancelled);
    };
    const fail = (error: unknown) => {
      cleanup();
      reject(error);
    };
    const cancelled = () =>
      fail(
        new BridgeError("DESKTOP_STATE_CANCELLED", "desktop startup cancelled"),
      );
    const timer = setTimeout(
      () =>
        fail(
          new BridgeError("DESKTOP_STATE_TIMEOUT", "desktop startup timed out"),
        ),
      timeout,
    );
    signal.addEventListener("abort", cancelled, { once: true });
    if (signal.aborted) cancelled();
    operation.then((value) => {
      cleanup();
      resolve(value);
    }, fail);
  });
}
