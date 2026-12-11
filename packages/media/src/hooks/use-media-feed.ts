import { useAutoRefresh } from "@assemble/ui/hooks/use-auto-refresh";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { MediaClient } from "../client";
import type {
  MediaCapabilities,
  MediaEntry,
  MediaList,
  MediaQuery,
} from "../model";
import { reconcileMediaEntries } from "./reconcile-list";
import { type MediaAccessFailure, mediaErrorCode } from "./use-media-task";

interface Feed {
  key: string;
  list: MediaList | null;
  capabilities: MediaCapabilities | null;
  pending: boolean;
  error: unknown;
  hasMore: boolean;
}
interface Reader {
  cancel: AbortController;
  pages: Map<number, MediaList>;
  next: number;
  pending: boolean;
  complete: boolean;
  request: (page: number) => Promise<void>;
  revalidate: (signal: AbortSignal) => Promise<void>;
}
const initial = (key: string): Feed => ({
  key,
  list: null,
  capabilities: null,
  pending: true,
  error: null,
  hasMore: true,
});

/** 缓存先呈现、网络随后核对；翻到下一批时追加卡片，不替换已经浏览的内容。 */
export function useMediaFeed(
  client: MediaClient,
  query: MediaQuery,
  revision: number,
  enabled: boolean,
  onAccessFailure?: (failure: MediaAccessFailure) => void,
) {
  const key = JSON.stringify({ ...query, page: 1, pageSize: 24 });
  const normalized: MediaQuery = useMemo(() => JSON.parse(key), [key]);
  const [feed, setFeed] = useState<Feed>(() => initial(key));
  const reader = useRef<Reader | null>(null);
  const failure = useRef(onAccessFailure);
  failure.current = onAccessFailure;
  useEffect(() => {
    if (!enabled) return;
    const owner: Reader = {
      cancel: new AbortController(),
      pages: new Map(),
      next: 1,
      pending: false,
      complete: false,
      revalidate: async (signal) => {
        if (owner.pending || owner.cancel.signal.aborted) return;
        owner.pending = true;
        try {
          const pages = new Map<number, MediaList>();
          const count = Math.max(1, owner.pages.size);
          let last: MediaList | null = null;
          for (let page = 1; page <= count; page++) {
            last = await client.list({ ...normalized, page }, signal);
            if (signal.aborted || owner.cancel.signal.aborted) return;
            if (last.page !== page) break;
            pages.set(page, last);
            if (page * last.pageSize >= last.total) break;
          }
          const capabilities = await client.capabilities(signal);
          if (signal.aborted || owner.cancel.signal.aborted || !last) return;
          const entries = new Map<string, MediaEntry>();
          for (const page of pages.values())
            for (const entry of page.items) entries.set(entry.id, entry);
          const previous = [...owner.pages.values()].flatMap(
            (page) => page.items,
          );
          const items = reconcileMediaEntries(previous, [...entries.values()]);
          const stable = new Map(items.map((entry) => [entry.id, entry]));
          for (const [index, page] of pages)
            pages.set(index, {
              ...page,
              items: page.items.map((entry) => stable.get(entry.id) ?? entry),
            });
          owner.pages = pages;
          owner.next = pages.size + 1;
          owner.complete = pages.size * last.pageSize >= last.total;
          setFeed({
            key,
            list: { ...last, items },
            capabilities,
            pending: false,
            error: null,
            hasMore: !owner.complete,
          });
        } catch (error) {
          if (signal.aborted || owner.cancel.signal.aborted) return;
          const code = mediaErrorCode(error);
          if (code === "UNAUTHORIZED" || code === "FORBIDDEN") {
            owner.pages.clear();
            setFeed({ ...initial(key), pending: false, error });
            failure.current?.(
              code === "UNAUTHORIZED" ? "signedOut" : "forbidden",
            );
          } else setFeed((previous) => ({ ...previous, error }));
        } finally {
          owner.pending = false;
        }
      },
      request: async (page) => {
        if (owner.pending || owner.complete || owner.cancel.signal.aborted)
          return;
        owner.pending = true;
        setFeed((previous) => ({ ...previous, pending: true, error: null }));
        const signal = owner.cancel.signal;
        const accept = (value: MediaList) => {
          if (signal.aborted || value.page !== page) return;
          owner.pages.set(page, value);
          // 更新中的名单可能跨页重复，保留首次位置并采用最新资料。
          const entries = new Map<string, MediaEntry>();
          for (const chunk of owner.pages.values())
            for (const entry of chunk.items) entries.set(entry.id, entry);
          setFeed((previous) => ({
            ...previous,
            key,
            list: { ...value, items: [...entries.values()] },
            hasMore: value.page * value.pageSize < value.total,
          }));
        };
        try {
          // 缓存不可用不阻断在线读取；账户与内容校验仍由各端传输层负责。
          const cached =
            revision > 0
              ? null
              : await client
                  .cachedList?.({ ...normalized, page }, signal)
                  .catch(() => null);
          if (cached) accept(cached);
          signal.throwIfAborted();
          const [value, capabilities] = await Promise.all([
            client.list({ ...normalized, page }, signal),
            page === 1 ? client.capabilities(signal) : Promise.resolve(null),
          ]);
          signal.throwIfAborted();
          accept(value);
          owner.next = page + 1;
          owner.complete =
            value.page !== page || value.page * value.pageSize >= value.total;
          if (value.page !== page)
            setFeed((previous) => ({ ...previous, hasMore: false }));
          if (capabilities)
            setFeed((previous) => ({ ...previous, capabilities }));
        } catch (error) {
          if (!signal.aborted) {
            const code = mediaErrorCode(error);
            if (code === "UNAUTHORIZED" || code === "FORBIDDEN") {
              owner.pages.clear();
              setFeed({ ...initial(key), pending: false, error });
              failure.current?.(
                code === "UNAUTHORIZED" ? "signedOut" : "forbidden",
              );
            } else setFeed((previous) => ({ ...previous, error }));
          }
        } finally {
          owner.pending = false;
          if (!signal.aborted)
            setFeed((previous) => ({ ...previous, pending: false }));
        }
      },
    };
    reader.current = owner;
    setFeed(initial(key));
    void owner.request(1);
    return () => {
      owner.cancel.abort();
      if (reader.current === owner) reader.current = null;
    };
  }, [client, normalized, key, revision, enabled]);
  useAutoRefresh(async (signal) => reader.current?.revalidate(signal), {
    enabled: enabled && !feed.pending,
    identity: client,
    resources: ["media"],
    failed: Boolean(feed.error),
    scope: `${key}:${revision}`,
  });
  const loadMore = useCallback(() => {
    const owner = reader.current;
    if (owner) void owner.request(owner.next);
  }, []);
  return { ...(feed.key === key ? feed : initial(key)), loadMore };
}
