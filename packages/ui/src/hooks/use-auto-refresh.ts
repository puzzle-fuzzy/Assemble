import { useEffect, useRef } from "react";
import {
  type ContentResource,
  contentResources,
  isContentResource,
} from "../lib/content-changes";
import { observeContent } from "../lib/observe-content";

export { observeContent as observeAutoRefresh } from "../lib/observe-content";

/** 首次读取仍由业务负责；账户、查询或面板切换会取消旧对账。 */
export function useAutoRefresh(
  read: (signal: AbortSignal) => Promise<unknown>,
  {
    enabled = true,
    scope,
    identity,
    active = true,
    resources = contentResources,
    failed = false,
  }: {
    enabled?: boolean;
    scope?: unknown;
    identity?: unknown;
    active?: boolean;
    resources?: readonly ContentResource[];
    failed?: boolean;
  } = {},
) {
  const latest = useRef(read);
  latest.current = read;
  const status = useRef({ enabled, active, failed });
  status.current = { enabled, active, failed };
  const observer = useRef<ReturnType<typeof observeContent> | null>(null);
  const resourceKey = resources.join("|");
  const wasActive = useRef(active);
  useEffect(() => {
    void scope;
    void identity;
    const owner = observeContent((signal) => latest.current(signal), {
      resources: resourceKey.split("|").filter(isContentResource),
      canRead: () => status.current.enabled && status.current.active,
      failed: () => status.current.failed,
    });
    observer.current = owner;
    if (status.current.failed) owner.retry();
    return () => {
      owner();
      if (observer.current === owner) observer.current = null;
    };
  }, [scope, identity, resourceKey]);
  useEffect(() => {
    if (enabled && active) {
      if (!wasActive.current) observer.current?.trigger();
      else observer.current?.resume();
    } else observer.current?.pause();
    wasActive.current = active;
  }, [enabled, active]);
  useEffect(() => {
    if (failed) observer.current?.retry();
    else observer.current?.healthy();
  }, [failed]);
}
