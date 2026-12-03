export const SHARED_TEXT_MAX_BYTES = 64 * 1024;

export interface SharedText {
  text: string;
  version: number;
}

export interface SharedTextBridge {
  get(): Promise<SharedText>;
  put(input: SharedText): Promise<SharedText>;
}

export function isSharedText(value: unknown): value is SharedText {
  if (typeof value !== "object" || value === null) return false;
  const { text, version } = value as Partial<SharedText>;
  return (
    typeof version === "number" &&
    Number.isSafeInteger(version) &&
    version >= 0 &&
    typeof text === "string" &&
    new TextEncoder().encode(text).length <= SHARED_TEXT_MAX_BYTES
  );
}
