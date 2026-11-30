// 字段与 assemble-protocol/src/admin.rs 保持一致；不读取或保存浏览器会话 Cookie。
export interface AdminAccount {
  id: string;
  displayName: string;
  email: string | null;
  avatarUrl: string | null;
}

export interface AdminSession {
  account: AdminAccount;
  csrfToken: string;
}

export interface AdminOverview {
  users: number;
  devices: number;
  onlineDevices: number;
  registrationsToday: number;
  storage: AdminStorage;
}

export interface AdminStorageAccount extends AdminAccount {
  contentBytes: number;
}

export interface AdminStorage {
  trashBytes?: number;
  reclaimableBytes?: number | null;
  uploadReservedBytes?: number | null;
  uploadTempBytes?: number | null;
  contentBytes: number;
  budgetBytes: number;
  databaseBytes: number | null;
  diskAvailableBytes: number | null;
  warningPercent: number;
  budgetWarning: boolean;
  diskWarning: boolean;
  topAccounts: AdminStorageAccount[];
}

export interface AdminUser extends AdminAccount {
  createdAt: string;
  lastLoginAt: string | null;
  hasGithub: boolean;
  isSuperAdmin: boolean;
  suspended: boolean;
  deviceCount: number;
  onlineDeviceCount: number;
}

export interface AdminDevice {
  id: string;
  accountId: string;
  accountDisplayName: string;
  accountEmail: string | null;
  name: string;
  platform: "windows" | "macos" | "linux" | "ios" | "other";
  online: boolean;
  createdAt: string;
  lastSeenAt: string | null;
}

export interface AdminDriveFile {
  id: string;
  accountId: string;
  accountDisplayName: string;
  accountEmail: string | null;
  name: string;
  size: number;
  mimeType: string | null;
  createdAt: string;
}

export interface AdminLogin {
  id: string;
  accountId: string;
  displayName: string;
  email: string | null;
  method: "email" | "github";
  occurredAt: string;
}

export interface AdminPage<T> {
  items: T[];
  total: number;
  page: number;
  pageSize: number;
}

export interface AdminUserDetail {
  user: AdminUser;
  devices: AdminDevice[];
  logins: AdminLogin[];
}

export type AccessFailure = "signedOut" | "forbidden";
export type RequestFailure =
  | AccessFailure
  | "notFound"
  | "unavailable"
  | "invalid"
  | "csrfRejected";

export class AdminRequestError extends Error {
  constructor(
    readonly kind: RequestFailure,
    readonly code?: string,
  ) {
    super("ADMIN_REQUEST_FAILED");
  }
}

type WriteRequest = {
  csrfToken: string;
  method?: "POST" | "PUT" | "DELETE";
} & ({ body?: unknown; file?: never } | { body?: never; file: File });

export async function request<T>(
  path: string,
  signal: AbortSignal,
  write?: WriteRequest,
): Promise<T> {
  const contentType = write?.file
    ? "application/zip"
    : write?.body !== undefined
      ? "application/json"
      : undefined;
  const response = await fetch(path, {
    method: write ? (write.method ?? "POST") : "GET",
    credentials: "same-origin",
    cache: "no-store",
    headers: {
      Accept: "application/json",
      ...(write ? { "X-CSRF-Token": write.csrfToken } : {}),
      ...(contentType ? { "Content-Type": contentType } : {}),
    },
    redirect: "error",
    signal,
    body:
      write?.file ??
      (write?.body !== undefined ? JSON.stringify(write.body) : undefined),
  });
  if (!response.ok) {
    let code: string | undefined;
    if (write || response.status === 403) {
      try {
        const body: unknown = await response.json();
        if (
          typeof body === "object" &&
          body !== null &&
          "error" in body &&
          typeof body.error === "object" &&
          body.error !== null &&
          "code" in body.error &&
          typeof body.error.code === "string"
        ) {
          code = body.error.code;
        }
      } catch {
        /* 错误正文不可信，不将诊断放进界面。 */
      }
    }
    const kind: RequestFailure =
      response.status === 401
        ? "signedOut"
        : response.status === 403 && code === "CSRF_REJECTED"
          ? "csrfRejected"
          : response.status === 403
            ? "forbidden"
            : response.status === 404
              ? "notFound"
              : response.status === 400
                ? "invalid"
                : "unavailable";
    throw new AdminRequestError(kind, code);
  }
  return response.status === 204
    ? (undefined as T)
    : (response.json() as Promise<T>);
}

export function adminDriveDownloadPath(id: string) {
  return `/v1/admin/drive/files/${encodeURIComponent(id)}/content`;
}

export function listPath(
  name: "users" | "devices" | "logins" | "drive/files",
  query: string,
  page: number,
  pageSize = 20,
) {
  const parameters = new URLSearchParams({
    q: query,
    page: String(page),
    pageSize: String(pageSize),
  });
  return `/v1/admin/${name}?${parameters}`;
}
