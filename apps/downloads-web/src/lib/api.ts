export const kinds = ["hls", "bilibili", "douyin", "magnet"] as const;
export type Kind = (typeof kinds)[number];
export const phases = [
  "receiving",
  "queued",
  "downloading",
  "muxing",
  "verifying",
  "completed",
  "failed",
  "cancelled",
  "interrupted",
  "paused",
] as const;
export type Phase = (typeof phases)[number];
export type FileView = { id: number; name: string; size: number };
export type Preview = {
  id: string;
  kind: Kind;
  title: string;
  sourceHost: string;
  variants: {
    id: string;
    width: number | null;
    height: number | null;
    bandwidth: number | null;
  }[];
  files?: FileView[];
};
export type Task = {
  download: {
    id: string;
    kind: Kind;
    phase: Phase;
    title: string;
    fileName: string | null;
    receivedBytes: number;
    totalBytes: number | null;
    bytesPerSecond: number;
    errorCode: string | null;
    retryable: boolean;
  };
  files: FileView[];
};
export type View = {
  expiresAt: string;
  toolsAvailable: boolean;
  tasks: Task[];
};
export type Input = { kind: Kind; url: string; pageUrl?: string };
export type Start = {
  requestId: string;
  previewId: string;
  variantId: string;
  fileIds: number[];
};
const root = "/v1/web-downloads";
const record = (value: unknown): value is Record<string, unknown> =>
  !!value && typeof value === "object" && !Array.isArray(value);
const text = (value: unknown): value is string => typeof value === "string";
const number = (value: unknown): value is number =>
  typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
const nullable = (value: unknown) => value === null || number(value);
const file = (value: unknown): value is FileView =>
  record(value) && number(value.id) && text(value.name) && number(value.size);
export function isView(value: unknown): value is View {
  return (
    record(value) &&
    text(value.expiresAt) &&
    Number.isFinite(Date.parse(value.expiresAt)) &&
    typeof value.toolsAvailable === "boolean" &&
    Array.isArray(value.tasks) &&
    value.tasks.length <= 100 &&
    value.tasks.every((item) => {
      if (
        !record(item) ||
        !Array.isArray(item.files) ||
        !item.files.every(file) ||
        !record(item.download)
      )
        return false;
      const task = item.download;
      return (
        text(task.id) &&
        /^[a-f0-9]{32}$/i.test(task.id) &&
        kinds.some((kind) => kind === task.kind) &&
        phases.some((phase) => phase === task.phase) &&
        text(task.title) &&
        (task.fileName === null || text(task.fileName)) &&
        number(task.receivedBytes) &&
        nullable(task.totalBytes) &&
        number(task.bytesPerSecond) &&
        (task.errorCode === null || text(task.errorCode)) &&
        typeof task.retryable === "boolean"
      );
    })
  );
}
export function isPreview(value: unknown): value is Preview {
  return (
    record(value) &&
    text(value.id) &&
    /^[a-f0-9]{32}$/i.test(value.id) &&
    kinds.some((kind) => kind === value.kind) &&
    text(value.title) &&
    text(value.sourceHost) &&
    Array.isArray(value.variants) &&
    value.variants.length > 0 &&
    value.variants.every(
      (item) =>
        record(item) &&
        text(item.id) &&
        nullable(item.width) &&
        nullable(item.height) &&
        nullable(item.bandwidth),
    ) &&
    (value.files === undefined ||
      (Array.isArray(value.files) && value.files.every(file)))
  );
}
export class ApiError extends Error {
  constructor(readonly code: string) {
    super(code);
  }
}
export function errorCode(error: unknown) {
  return error instanceof ApiError ? error.code : "networkError";
}
async function request(
  path: string,
  input?: unknown,
  signal?: AbortSignal,
): Promise<unknown> {
  const response = await fetch(`${root}${path}`, {
    method: input === undefined ? "GET" : "POST",
    credentials: "same-origin",
    cache: "no-store",
    signal: signal
      ? AbortSignal.any([signal, AbortSignal.timeout(120_000)])
      : AbortSignal.timeout(120_000),
    headers: {
      "x-assemble-web-downloads": "1",
      ...(input === undefined ? {} : { "content-type": "application/json" }),
    },
    ...(input === undefined ? {} : { body: JSON.stringify(input) }),
  });
  const data: unknown = await response.json();
  if (!response.ok)
    throw new ApiError(
      record(data) && text(data.code) ? data.code : "networkError",
    );
  return data;
}
function view(value: unknown): View {
  if (!isView(value)) throw new ApiError("networkError");
  return value;
}
export interface Api {
  session(signal?: AbortSignal): Promise<View>;
  prepare(input: Input, signal?: AbortSignal): Promise<Preview>;
  start(input: Start): Promise<void>;
  action(id: string, action: string): Promise<View>;
  subscribe(
    update: (view: View) => void,
    error: (expired: boolean) => void,
  ): () => void;
}
export const api: Api = {
  async session(signal) {
    return view(await request("/session", {}, signal));
  },
  async prepare(input, signal) {
    const result = await request("/prepare", input, signal);
    if (!isPreview(result)) throw new ApiError("networkError");
    return result;
  },
  async start(input) {
    const result = await request("/tasks", input);
    if (!record(result) || !text(result.id)) throw new ApiError("networkError");
  },
  async action(id, action) {
    return view(
      await request(
        `/tasks/${encodeURIComponent(id)}/${encodeURIComponent(action)}`,
        {},
      ),
    );
  },
  subscribe(update, error) {
    const source = new EventSource(`${root}/events`);
    source.addEventListener("snapshot", (event) => {
      try {
        update(view(JSON.parse(event.data)));
      } catch {
        error(false);
      }
    });
    source.addEventListener("expired", () => {
      source.close();
      error(true);
    });
    source.onerror = () => error(false);
    return () => source.close();
  },
};
export function fileUrl(id: string, fileId: number) {
  return `${root}/tasks/${encodeURIComponent(id)}/files/${fileId}`;
}
export const active = (phase: Phase) =>
  ["receiving", "queued", "downloading", "muxing", "verifying"].includes(phase);
export function bytes(value: number) {
  const unit = Math.min(
    4,
    Math.floor(Math.log(Math.max(1, value)) / Math.log(1024)),
  );
  return `${(value / 1024 ** unit).toFixed(unit ? 1 : 0)} ${["B", "KB", "MB", "GB", "TB"][unit]}`;
}
