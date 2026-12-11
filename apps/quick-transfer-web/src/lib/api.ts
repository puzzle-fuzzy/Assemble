import { isSession, type Session } from "./protocol";

export class QuickError extends Error {
  constructor(readonly code: string) {
    super(code);
  }
}
export function codeFor(error: unknown): string {
  return error instanceof QuickError
    ? error.code
    : error instanceof Error && /^QUICK_[A-Z_]+$/.test(error.message)
      ? error.message
      : "QUICK_CONNECTION";
}
export function delay(ms: number, signal: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    if (signal.aborted) {
      reject(new QuickError("QUICK_CLOSED"));
      return;
    }
    const stop = () => {
      clearTimeout(timer);
      reject(new QuickError("QUICK_CLOSED"));
    };
    const timer = setTimeout(() => {
      signal.removeEventListener("abort", stop);
      resolve();
    }, ms);
    signal.addEventListener("abort", stop, { once: true });
  });
}
export async function request(
  path: string,
  method: string,
  body: unknown,
  lifetime: AbortSignal,
  timeoutMs = 30000,
): Promise<unknown> {
  const abort = new AbortController();
  const stop = () => abort.abort();
  if (lifetime.aborted) throw new QuickError("QUICK_CLOSED");
  lifetime.addEventListener("abort", stop, { once: true });
  const timeout = setTimeout(stop, timeoutMs);
  try {
    const response = await fetch(path, {
      method,
      credentials: "same-origin",
      cache: "no-store",
      redirect: "error",
      referrerPolicy: "no-referrer",
      headers: {
        "x-assemble-quick": "1",
        ...(body === undefined ? {} : { "content-type": "application/json" }),
      },
      body: body === undefined ? undefined : JSON.stringify(body),
      signal: abort.signal,
    });
    if (!response.ok) {
      let code = "QUICK_CONNECTION";
      try {
        const value = await response.json();
        if (
          typeof value?.error?.code === "string" &&
          /^QUICK_[A-Z_]+$/.test(value.error.code)
        )
          code = value.error.code;
      } catch {
        /* 代理返回的非 JSON 错误不回显给用户。 */
      }
      throw new QuickError(code);
    }
    return response.status === 204 ? undefined : await response.json();
  } catch (error) {
    if (lifetime.aborted) throw new QuickError("QUICK_CLOSED");
    if (error instanceof QuickError) throw error;
    throw new QuickError("QUICK_CONNECTION");
  } finally {
    clearTimeout(timeout);
    lifetime.removeEventListener("abort", stop);
  }
}

export async function openSession(
  proof: string,
  signal: AbortSignal,
  room?: string,
): Promise<Session> {
  const path = room ? `/v1/quick/rooms/${room}/join` : "/v1/quick/rooms";
  const value = await request(path, "POST", { proof }, signal);
  if (
    !isSession(value) ||
    value.role !== (room ? "receiver" : "sender") ||
    (room && value.roomId !== room)
  )
    throw new QuickError("QUICK_INVALID");
  return value;
}
