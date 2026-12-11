/** 同时识别 HTTP 适配与具名桌面命令，失去读取权限时不能继续展示旧内容。 */
export function isAccessError(error: unknown): boolean {
  if (typeof error !== "object" || error === null) return false;
  return (
    ("code" in error &&
      (error.code === "UNAUTHORIZED" || error.code === "FORBIDDEN")) ||
    ("status" in error && (error.status === 401 || error.status === 403))
  );
}
