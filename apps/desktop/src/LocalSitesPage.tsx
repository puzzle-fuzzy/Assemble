import { Button } from "@assemble/ui/button";
import { DataTable, type DataTableColumn } from "@assemble/ui/data-table";
import {
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyTitle,
} from "@assemble/ui/empty";
import { ErrorToast } from "@assemble/ui/sonner";
import {
  Copy,
  ExternalLink,
  FolderPlus,
  RefreshCw,
  Square,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { LocalSite, LocalSitesBridge } from "@/lib/local-sites";
import {
  localSitesError,
  localSitesText as t,
  useLocalSitesTranslation,
} from "@/lib/local-sites-i18n";
import type { SendMenuState } from "@/lib/types";

interface Reader {
  alive: boolean;
  revision: number;
  pending: Set<string>;
  refresh: () => Promise<void>;
}

export function LocalSitesPage({
  source,
  sendMenu = "unsupported",
}: {
  source: LocalSitesBridge;
  sendMenu?: SendMenuState;
}) {
  useLocalSitesTranslation();
  const [items, setItems] = useState<LocalSite[] | null>(null);
  const [reading, setReading] = useState(false);
  const [readFailed, setReadFailed] = useState(false);
  const [watchFailed, setWatchFailed] = useState(false);
  const [pending, setPending] = useState<string[]>([]);
  const [failure, setFailure] = useState<unknown>(null);
  const [copied, setCopied] = useState(false);
  const reader = useRef<Reader | null>(null);

  useEffect(() => {
    let loading = false;
    let queued = false;
    let unlisten: (() => void) | undefined;
    const owner: Reader = {
      alive: true,
      revision: 0,
      pending: new Set(),
      refresh: async () => {
        if (!owner.alive) return;
        queued = true;
        if (loading) return;
        loading = true;
        setReading(true);
        try {
          while (owner.alive && queued) {
            queued = false;
            const revision = owner.revision;
            try {
              const value = await source.list();
              if (!owner.alive) return;
              if (revision !== owner.revision) {
                queued = true;
                continue;
              }
              setItems(value);
              setReadFailed(false);
            } catch {
              if (owner.alive && revision === owner.revision)
                setReadFailed(true);
            }
          }
        } finally {
          loading = false;
          if (owner.alive) setReading(false);
        }
      },
    };
    reader.current = owner;
    setItems(null);
    setPending([]);
    setFailure(null);
    setCopied(false);
    setReadFailed(false);
    setWatchFailed(false);
    // 先订阅再读名单；注册期间到达的变化由第一次成功订阅后的读取补齐。
    void source
      .subscribe(() => void owner.refresh())
      .then(
        (release) => {
          if (!owner.alive) release();
          else {
            unlisten = release;
            void owner.refresh();
          }
        },
        () => {
          if (owner.alive) setWatchFailed(true);
        },
      );
    void owner.refresh();
    return () => {
      owner.alive = false;
      unlisten?.();
      if (reader.current === owner) reader.current = null;
    };
  }, [source]);

  async function run<T>(
    key: string,
    action: () => Promise<T>,
    updated?: (value: T) => void,
  ) {
    const owner = reader.current;
    if (!owner?.alive || owner.pending.has(key)) return;
    owner.pending.add(key);
    owner.revision++;
    setPending([...owner.pending]);
    setFailure(null);
    setCopied(false);
    try {
      const value = await action();
      if (!owner.alive) return;
      // 读请求可能在操作完成前发出，不能让旧名单把刚停止的服务放回来。
      owner.revision++;
      updated?.(value);
      await owner.refresh();
    } catch (error) {
      if (owner.alive) {
        setFailure(error);
        owner.revision++;
        void owner.refresh();
      }
    } finally {
      owner.pending.delete(key);
      if (owner.alive) setPending([...owner.pending]);
    }
  }

  function start() {
    void run(
      "start",
      () => source.chooseAndStart(),
      (service) => {
        if (service)
          setItems((current) => [
            ...(current ?? []).filter((item) => item.id !== service.id),
            service,
          ]);
      },
    );
  }

  const columns: DataTableColumn<LocalSite>[] = [
    {
      id: "name",
      label: t("folder"),
      hideable: false,
      className: "min-w-40 max-w-64",
      cell: (site) => (
        <span className="block truncate font-medium" title={site.name}>
          {site.name}
        </span>
      ),
    },
    {
      id: "port",
      label: t("port"),
      hideable: false,
      cell: (site) => <span className="tabular-nums">{site.port}</span>,
    },
    {
      id: "addresses",
      label: t("addresses"),
      hideable: false,
      className: "min-w-56",
      cell: (site) => (
        <div className="space-y-1 font-mono text-xs">
          {site.urls.map((url) => (
            <div key={url}>{url}</div>
          ))}
        </div>
      ),
    },
    {
      id: "actions",
      label: t("actions"),
      hideable: false,
      cell: (site) => {
        const busy = pending.includes(site.id);
        return (
          <div className="flex items-center gap-1">
            <Button
              variant="ghost"
              size="sm"
              disabled={busy}
              aria-label={t("copyNamed", { name: site.name, port: site.port })}
              onClick={() =>
                void run(
                  site.id,
                  () => source.copy(site.id),
                  () => setCopied(true),
                )
              }
            >
              <Copy aria-hidden="true" />
              {t("copy")}
            </Button>
            <Button
              variant="ghost"
              size="sm"
              disabled={busy}
              aria-label={t("openNamed", { name: site.name, port: site.port })}
              onClick={() => void run(site.id, () => source.open(site.id))}
            >
              <ExternalLink aria-hidden="true" />
              {t("open")}
            </Button>
            <Button
              variant="outline"
              size="sm"
              disabled={busy}
              aria-label={t("stopNamed", { name: site.name, port: site.port })}
              onClick={() =>
                void run(
                  site.id,
                  () => source.stop(site.id),
                  () =>
                    setItems((current) =>
                      (current ?? []).filter((item) => item.id !== site.id),
                    ),
                )
              }
            >
              <Square aria-hidden="true" />
              {t("stop")}
            </Button>
          </div>
        );
      },
    },
  ];

  return (
    <section className="flex min-w-0 flex-col gap-4" aria-label={t("title")}>
      {items && items.length > 0 ? (
        <p className="text-sm text-muted-foreground">{t("description")}</p>
      ) : null}
      <ErrorToast
        message={
          failure
            ? localSitesError(failure)
            : readFailed || watchFailed
              ? t(readFailed ? "readFailed" : "watchFailed")
              : null
        }
      />
      {copied ? (
        <p role="status" className="text-sm text-muted-foreground">
          {t("copied")}
        </p>
      ) : null}
      <DataTable
        label={t("title")}
        data={items ?? []}
        columns={columns}
        getRowLabel={(site) => site.name}
        selectable={false}
        reorderable={false}
        toolbar={
          <p role="status" aria-live="polite" className="text-sm font-medium">
            {items === null
              ? t(readFailed ? "readFailed" : "loading")
              : t("running", { count: items.length })}
          </p>
        }
        actions={
          <>
            <Button
              variant="outline"
              disabled={reading}
              onClick={() => void reader.current?.refresh()}
            >
              <RefreshCw aria-hidden="true" />
              {t("refresh")}
            </Button>
            <Button disabled={pending.includes("start")} onClick={start}>
              <FolderPlus aria-hidden="true" />
              {t(pending.includes("start") ? "starting" : "choose")}
            </Button>
          </>
        }
        emptyState={
          <Empty className="py-10">
            <EmptyHeader>
              <EmptyTitle>
                {items === null
                  ? t(readFailed ? "readFailed" : "loading")
                  : t("empty")}
              </EmptyTitle>
              {items === null ? null : (
                <EmptyDescription>
                  {t(
                    sendMenu === "enabled"
                      ? "emptyDescriptionWithMenu"
                      : sendMenu === "disabled"
                        ? "emptyDescriptionMenuDisabled"
                        : "emptyDescription",
                  )}
                </EmptyDescription>
              )}
            </EmptyHeader>
          </Empty>
        }
      />
    </section>
  );
}
