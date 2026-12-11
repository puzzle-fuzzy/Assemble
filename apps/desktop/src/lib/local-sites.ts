import type { UnlistenFn } from "@tauri-apps/api/event";

/** 只包含可展示的目录名；文件系统路径始终留在 Rust 侧。 */
export interface LocalSite {
  id: string;
  name: string;
  port: number;
  urls: string[];
  startedAt: string;
}

export interface LocalSitesBridge {
  list(): Promise<LocalSite[]>;
  chooseAndStart(): Promise<LocalSite | null>;
  stop(id: string): Promise<void>;
  open(id: string): Promise<void>;
  copy(id: string): Promise<void>;
  subscribe(changed: () => void): Promise<UnlistenFn>;
  subscribeFocus?(changed: () => void): Promise<UnlistenFn>;
}

function localUrl(value: unknown, port: number): value is string {
  if (typeof value !== "string") return false;
  try {
    const url = new URL(value);
    const parts = url.hostname.split(".").map(Number);
    const ipv4 =
      parts.length === 4 &&
      parts.every((part) => Number.isInteger(part) && part >= 0 && part <= 255);
    const local =
      url.hostname === "localhost" ||
      (ipv4 &&
        (parts[0] === 127 ||
          parts[0] === 10 ||
          (parts[0] === 172 &&
            parts[1] !== undefined &&
            parts[1] >= 16 &&
            parts[1] <= 31) ||
          (parts[0] === 192 && parts[1] === 168) ||
          (parts[0] === 169 && parts[1] === 254)));
    return (
      local &&
      url.protocol === "http:" &&
      Number(url.port || "80") === port &&
      !url.username &&
      !url.password &&
      url.pathname === "/" &&
      !url.search &&
      !url.hash
    );
  } catch {
    return false;
  }
}

export function isLocalSite(value: unknown): value is LocalSite {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const item = value as Partial<LocalSite>;
  return (
    Object.keys(value).every((key) =>
      ["id", "name", "port", "urls", "startedAt"].includes(key),
    ) &&
    typeof item.id === "string" &&
    item.id.length > 0 &&
    typeof item.name === "string" &&
    item.name.trim().length > 0 &&
    typeof item.port === "number" &&
    Number.isInteger(item.port) &&
    item.port > 0 &&
    item.port <= 65535 &&
    Array.isArray(item.urls) &&
    item.urls.length > 0 &&
    item.urls.every((url) => localUrl(url, item.port as number)) &&
    new Set(item.urls).size === item.urls.length &&
    typeof item.startedAt === "string" &&
    Number.isFinite(Date.parse(item.startedAt))
  );
}

export function isLocalSites(value: unknown): value is LocalSite[] {
  return (
    Array.isArray(value) &&
    value.every(isLocalSite) &&
    new Set(value.map((site) => site.id)).size === value.length &&
    new Set(value.map((site) => site.port)).size === value.length
  );
}
