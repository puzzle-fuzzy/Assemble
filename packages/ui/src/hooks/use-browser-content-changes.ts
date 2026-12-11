import { useEffect } from "react";
import {
  contentResources,
  invalidateContent,
  isContentResource,
} from "../lib/content-changes";

/** 一页只建立一条同源流；身份只由 HttpOnly 会话携带，URL 不携带凭据。 */
export function useBrowserContentChanges(
  accountId: string | null,
  enabled = true,
  admin = false,
) {
  useEffect(() => {
    if (!enabled || typeof EventSource === "undefined") return;
    let source: EventSource | null = null;
    const connect = () => {
      source?.close();
      source = null;
      if (document.visibilityState === "hidden") return;
      const next = new EventSource(`/v1/changes${admin ? "?admin=true" : ""}`);
      source = next;
      next.addEventListener("ready", (message) => {
        if (source !== next || message.data.length > 4096) return;
        try {
          const value: unknown = JSON.parse(message.data);
          if (value && typeof value === "object" && "accountId" in value) {
            if (value.accountId !== accountId) invalidateContent(["session"]);
            else
              invalidateContent(
                contentResources.filter((resource) => resource !== "session"),
              );
          }
        } catch {
          /* 不可信帧不会触发读取。 */
        }
      });
      next.addEventListener("content_changed", (message) => {
        if (source !== next || message.data.length > 4096) return;
        try {
          const value: unknown = JSON.parse(message.data);
          if (
            value &&
            typeof value === "object" &&
            "resource" in value &&
            isContentResource(value.resource)
          )
            invalidateContent([value.resource]);
        } catch {
          /* 不可信帧不会触发读取。 */
        }
      });
      next.addEventListener("auth_changed", () => {
        if (source !== next) return;
        next.close();
        source = null;
        invalidateContent(["session"]);
      });
      next.addEventListener("error", () => {
        if (source === next && next.readyState === EventSource.CLOSED)
          invalidateContent(["session"]);
      });
    };
    connect();
    document.addEventListener("visibilitychange", connect);
    return () => {
      source?.close();
      source = null;
      document.removeEventListener("visibilitychange", connect);
    };
  }, [accountId, enabled, admin]);
}
