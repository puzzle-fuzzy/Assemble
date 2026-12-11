import { isNativeReply, NATIVE_HOST, type PopupReply } from "./protocol";

export const MEMO_MENU_ID = "save-selection-to-memos";
export const WEB_PAGES = ["http://*/*", "https://*/*"];
const MAX_MEMO_LENGTH = 100_000;
const MAX_MESSAGE_BYTES = 512 * 1024;
const uuid =
  /^[a-f\d]{8}-[a-f\d]{4}-4[a-f\d]{3}-[89ab][a-f\d]{3}-[a-f\d]{12}$/i;

const memoErrors = {
  BROWSER_MEMO_TOO_LONG: "memoTooLong",
  BROWSER_MEMO_UNAVAILABLE: "memoUpgrade",
  BROWSER_INVALID_REQUEST: "memoInvalid",
  BROWSER_NOT_CONNECTED: "memoDisconnected",
  BROWSER_KEYCHAIN_UNAVAILABLE: "memoKeychainUnavailable",
  UNAUTHORIZED: "memoUnauthorized",
  CANCELLED: "memoCancelled",
  BROWSER_MEMO_SAVE_FAILED: "memoFailed",
} as const;

export function memoFeedback(reply: PopupReply): string {
  const key = reply.ok
    ? "memoSaved"
    : Object.hasOwn(memoErrors, reply.code)
      ? memoErrors[reply.code as keyof typeof memoErrors]
      : "memoFailed";
  return chrome.i18n.getMessage(key);
}

export interface MemoSelection {
  type: "saveMemoSelection";
  requestId: string;
  body: string;
}

export function isMemoSelection(value: unknown): value is MemoSelection {
  return (
    typeof value === "object" &&
    value !== null &&
    "type" in value &&
    value.type === "saveMemoSelection" &&
    "requestId" in value &&
    typeof value.requestId === "string" &&
    uuid.test(value.requestId) &&
    "body" in value &&
    typeof value.body === "string" &&
    Object.keys(value).length === 3
  );
}

export function memoRequest(requestId: string, body: string) {
  return { type: "saveMemo", input: { requestId, body } } as const;
}

export function selectionError(requestId: string, body: string): string | null {
  if (body.length > MAX_MEMO_LENGTH) return "BROWSER_MEMO_TOO_LONG";
  if (!uuid.test(requestId) || !body.trim()) return "BROWSER_INVALID_REQUEST";
  // JSON 会转义控制字符，正文字符数达标也可能超过本机通道的字节边界。
  const bytes = new TextEncoder().encode(
    JSON.stringify(memoRequest(requestId, body)),
  ).length;
  return bytes > MAX_MESSAGE_BYTES ? "BROWSER_MEMO_TOO_LONG" : null;
}

export async function saveMemo(
  runtime: Pick<typeof chrome.runtime, "sendNativeMessage">,
  requestId: string,
  body: string,
): Promise<PopupReply> {
  const error = selectionError(requestId, body);
  if (error) return { ok: false, code: error };
  try {
    const reply = await runtime.sendNativeMessage(
      NATIVE_HOST,
      memoRequest(requestId, body),
    );
    if (!isNativeReply(reply) || reply.taskId !== null)
      return { ok: false, code: "BROWSER_MEMO_UNAVAILABLE" };
    if (reply.ok && reply.errorCode === null) return { ok: true };
    return {
      ok: false,
      code:
        reply.errorCode && Object.hasOwn(memoErrors, reply.errorCode)
          ? reply.errorCode
          : "BROWSER_MEMO_SAVE_FAILED",
    };
  } catch {
    return { ok: false, code: "BROWSER_NOT_CONNECTED" };
  }
}
