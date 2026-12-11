import { Button } from "@assemble/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardFooter,
  CardHeader,
  CardTitle,
} from "@assemble/ui/card";
import { Checkbox } from "@assemble/ui/checkbox";
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@assemble/ui/controls/select";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "@assemble/ui/dialog";
import { Empty, EmptyHeader, EmptyTitle } from "@assemble/ui/empty";
import {
  Field,
  FieldError,
  FieldGroup,
  FieldLegend,
  FieldSet,
  FieldLabel as Label,
} from "@assemble/ui/field";
import { Input } from "@assemble/ui/input";
import { Progress } from "@assemble/ui/progress";
import { ErrorToast } from "@assemble/ui/sonner";
import { ToggleGroup, ToggleGroupItem } from "@assemble/ui/toggle-group";
import { HistoryIcon } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";
import { type Bridge, toBridgeError } from "@/lib/bridge";
import {
  downloadError,
  downloadText as t,
  useDownloadTranslation,
} from "@/lib/download-i18n";
import {
  type DownloadKind,
  type DownloadPreview,
  type DownloadsView,
  type DownloadTask,
  downloadProgress,
} from "@/lib/downloads";
import { formatStoredDate } from "@/lib/i18n";
import { formatSize } from "@/lib/transfer-text";

function isActiveDownload(task: DownloadTask) {
  return ["queued", "downloading", "receiving", "muxing", "verifying"].includes(
    task.phase,
  );
}

function isHistoricalDownload(task: DownloadTask) {
  return ["completed", "cancelled", "failed", "interrupted"].includes(
    task.phase,
  );
}

function focusDownload(taskId: string) {
  const row = document.getElementById(`network-download-${taskId}`);
  row?.focus({ preventScroll: true });
  row?.scrollIntoView?.({ block: "nearest" });
  return Boolean(row);
}

export function DownloadsPage({
  source,
  view,
  focusRequest,
}: {
  source: Bridge;
  view: DownloadsView | undefined;
  focusRequest?: { id: string | null; revision: number } | null;
}) {
  useDownloadTranslation();
  const id = useId();
  const locked = useRef(false);
  const mounted = useRef(true);
  const preparingMagnet = useRef(false);
  const returnToComposer = useRef(false);
  const historyFocus = useRef<string | null>(null);
  const [kind, setKind] = useState<DownloadKind>("hls");
  const [url, setUrl] = useState("");
  const [page, setPage] = useState("");
  const [preview, setPreview] = useState<DownloadPreview | null>(null);
  const [fileIds, setFileIds] = useState<number[]>([]);
  const [variant, setVariant] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [pending, setPending] = useState(false);
  const [historyOpen, setHistoryOpen] = useState(false);
  const invalidUrl =
    error === "IMPORT_DOWNLOAD_LINK_NEEDED" ||
    error === "DOWNLOAD_INVALID_SOURCE";
  const tasks = view?.tasks ?? [];
  const activeTasks = tasks.filter((task) => !isHistoricalDownload(task));
  const history = tasks.filter(isHistoricalDownload);
  const focusedHistoryId = history.find(
    (task) => `network-download-${task.id}` === focusRequest?.id,
  )?.id;
  const focusRevision = focusRequest?.revision;

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      if (preparingMagnet.current) {
        // 退出页面后只释放准备中的解析，不停止已经提交的下载。
        void source.downloadCancelPreparation().catch(() => undefined);
      }
    };
  }, [source]);
  useEffect(() => {
    if (pending || (!invalidUrl && !returnToComposer.current)) return;
    returnToComposer.current = false;
    const input = document.getElementById(`${id}-url`);
    if (!input?.closest("[hidden]")) input?.focus();
  }, [id, invalidUrl, pending]);
  useEffect(() => {
    // 同一条失败通知再次打开时，也重新定位历史中的原任务。
    void focusRevision;
    if (!focusedHistoryId) return;
    historyFocus.current = focusedHistoryId;
    setHistoryOpen(true);
    if (focusDownload(focusedHistoryId)) historyFocus.current = null;
  }, [focusedHistoryId, focusRevision]);

  async function run(
    action: () => Promise<unknown>,
    invalidSourceError = "DOWNLOAD_INVALID_SOURCE",
    report = setError,
  ) {
    if (locked.current) return;
    locked.current = true;
    setPending(true);
    report(null);
    try {
      await action();
    } catch (cause) {
      if (mounted.current) {
        const code = toBridgeError(cause).code;
        report(code === "DOWNLOAD_INVALID_SOURCE" ? invalidSourceError : code);
      }
    } finally {
      locked.current = false;
      if (mounted.current) setPending(false);
    }
  }
  const runAction = (action: () => Promise<unknown>) =>
    run(action, "DOWNLOAD_INVALID_SOURCE", setActionError);
  function accept(value: DownloadPreview | null) {
    if (!value || !mounted.current) return;
    setPreview(value);
    setFileIds(value.files?.map((file) => file.id) ?? []);
    setVariant(value.variants[0]?.id ?? "");
    setUrl("");
    setPage("");
  }
  async function prepare(action: () => Promise<DownloadPreview | null>) {
    preparingMagnet.current = kind === "magnet";
    try {
      accept(await action());
    } finally {
      preparingMagnet.current = false;
    }
  }
  const invalidInput =
    error !== null &&
    [
      "DOWNLOAD_INVALID_SOURCE",
      "IMPORT_DOWNLOAD_LINK_NEEDED",
      "INVALID_INPUT",
    ].includes(error);

  return (
    <div className="flex min-w-0 flex-col gap-6">
      <ErrorToast message={actionError ? downloadError(actionError) : null} />
      <ErrorToast
        message={error && !invalidInput ? downloadError(error) : null}
      />
      <div className="flex flex-wrap items-center justify-between gap-3">
        <p className="min-w-0 break-words text-sm text-muted-foreground">
          {t("folder", { name: view?.folderName || t("defaultFolder") })}
        </p>
        <div className="flex flex-wrap gap-2">
          <Button
            type="button"
            variant="outline"
            disabled={pending}
            onClick={() => void runAction(() => source.downloadChooseFolder())}
          >
            {t("chooseFolder")}
          </Button>
          <Dialog
            open={historyOpen}
            onOpenChange={(open) => {
              setHistoryOpen(open);
              setActionError(null);
            }}
          >
            <DialogTrigger asChild>
              <Button type="button" variant="outline">
                <HistoryIcon data-icon="inline-start" aria-hidden="true" />
                {t("history")}
              </Button>
            </DialogTrigger>
            <DialogContent
              aria-describedby={undefined}
              className="flex max-h-[85dvh] flex-col sm:max-w-2xl motion-reduce:transition-none motion-reduce:data-open:animate-none motion-reduce:data-closed:animate-none"
              onOpenAutoFocus={(event) => {
                if (
                  historyFocus.current &&
                  focusDownload(historyFocus.current)
                ) {
                  historyFocus.current = null;
                  event.preventDefault();
                }
              }}
            >
              <DialogHeader>
                <DialogTitle>{t("history")}</DialogTitle>
              </DialogHeader>
              <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto overscroll-contain">
                {history.length ? (
                  <DownloadTaskList
                    tasks={history}
                    source={source}
                    pending={pending}
                    onAction={runAction}
                    onReactivate={() => setHistoryOpen(false)}
                    showDate
                  />
                ) : (
                  <Empty className="py-12">
                    <EmptyHeader>
                      <EmptyTitle>{t("historyEmpty")}</EmptyTitle>
                    </EmptyHeader>
                  </Empty>
                )}
              </div>
            </DialogContent>
          </Dialog>
        </div>
      </div>
      <div className="flex w-full max-w-3xl min-w-0 flex-col gap-4">
        {!view?.toolsAvailable && kind !== "magnet" ? (
          <p className="text-sm text-muted-foreground">{t("toolsMissing")}</p>
        ) : null}
        <form
          aria-label={t("new")}
          className="flex flex-col gap-4"
          onSubmit={(event) => {
            event.preventDefault();
            void run(async () => {
              if (!url.trim()) {
                setError("DOWNLOAD_INVALID_SOURCE");
                return;
              }
              await prepare(() =>
                source.downloadPrepare({
                  kind,
                  url,
                  pageUrl: kind === "hls" ? page || null : null,
                }),
              );
            });
          }}
        >
          <FieldGroup>
            <FieldSet>
              <FieldLegend variant="label">{t("source")}</FieldLegend>
              <ToggleGroup
                type="single"
                variant="segmented"
                spacing={1}
                className="w-full max-w-lg"
                value={kind}
                disabled={pending}
                aria-label={t("source")}
                onValueChange={(value) => {
                  if (!value) return;
                  setKind(value as DownloadKind);
                  setPreview(null);
                  setError(null);
                }}
              >
                {(["hls", "douyin", "bilibili", "magnet"] as const).map(
                  (value) => (
                    <ToggleGroupItem
                      key={value}
                      className="min-w-0 flex-1"
                      value={value}
                    >
                      {t(value)}
                    </ToggleGroupItem>
                  ),
                )}
              </ToggleGroup>
            </FieldSet>
            <Field>
              <Label htmlFor={`${id}-url`}>
                {t(
                  kind === "hls"
                    ? "hlsAddress"
                    : kind === "magnet"
                      ? "magnetAddress"
                      : kind === "bilibili"
                        ? "bilibiliAddress"
                        : "address",
                )}
              </Label>
              <Input
                id={`${id}-url`}
                name="url"
                autoCapitalize="none"
                value={url}
                onChange={(e) => {
                  setUrl(e.target.value);
                  setPreview(null);
                  setError(null);
                }}
                aria-invalid={invalidUrl}
                aria-describedby={invalidUrl ? `${id}-error` : undefined}
                disabled={pending}
                autoComplete="off"
                spellCheck={false}
                maxLength={16384}
              />
            </Field>
            {kind === "hls" ? (
              <Field>
                <Label htmlFor={`${id}-page`}>{t("page")}</Label>
                <Input
                  id={`${id}-page`}
                  name="pageUrl"
                  autoCapitalize="none"
                  value={page}
                  onChange={(e) => {
                    setPage(e.target.value);
                    setPreview(null);
                    setError(null);
                  }}
                  disabled={pending}
                  autoComplete="off"
                  spellCheck={false}
                  maxLength={16384}
                />
              </Field>
            ) : null}
            {kind === "magnet" ? (
              <p className="max-w-prose text-sm text-muted-foreground">
                {t("magnetHint")}
              </p>
            ) : null}
            <div className="flex flex-wrap gap-2">
              <Button
                type="submit"
                variant={preview ? "outline" : "default"}
                disabled={pending}
              >
                {t(pending ? "parsing" : "parse")}
              </Button>
              {pending && kind === "magnet" ? (
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => {
                    void source
                      .downloadCancelPreparation()
                      .catch((cause) => setError(toBridgeError(cause).code));
                  }}
                >
                  {t("cancelParse")}
                </Button>
              ) : null}
              {kind === "hls" ? (
                <Button
                  type="button"
                  variant="outline"
                  disabled={pending}
                  onClick={() =>
                    void run(
                      async () =>
                        accept(
                          await source.downloadImportHls(
                            url.trim() || null,
                            page || null,
                          ),
                        ),
                      url.trim() ? undefined : "IMPORT_DOWNLOAD_LINK_NEEDED",
                    )
                  }
                >
                  {t("import")}
                </Button>
              ) : null}
            </div>
          </FieldGroup>
        </form>
        {invalidInput && error ? (
          <FieldError id={`${id}-error`}>{downloadError(error)}</FieldError>
        ) : null}
        {preview ? (
          <Card size="sm">
            <CardHeader>
              <CardTitle className="break-words">{preview.title}</CardTitle>
              <CardDescription>
                {preview.sourceHost}
                {preview.kind === "magnet" ? ` · ${t("hostedMagnet")}` : ""}
              </CardDescription>
            </CardHeader>
            <CardContent>
              {preview.kind === "magnet" ? (
                <div className="flex flex-col gap-3">
                  <p className="text-sm">
                    {t("selectedFiles", {
                      count: fileIds.length,
                      size: formatSize(
                        (preview.files ?? [])
                          .filter((f) => fileIds.includes(f.id))
                          .reduce((n, f) => n + f.size, 0),
                      ),
                    })}
                  </p>
                  <div className="flex gap-2">
                    <Button
                      type="button"
                      size="sm"
                      variant="outline"
                      disabled={pending}
                      onClick={() =>
                        setFileIds(preview.files?.map((f) => f.id) ?? [])
                      }
                    >
                      {t("selectAll")}
                    </Button>
                    <Button
                      type="button"
                      size="sm"
                      variant="outline"
                      disabled={pending}
                      onClick={() => setFileIds([])}
                    >
                      {t("selectNone")}
                    </Button>
                  </div>
                  <ul
                    className="flex max-h-64 flex-col gap-2 overflow-auto"
                    aria-label={t("files")}
                  >
                    {(preview.files ?? []).map((file) => (
                      <li key={file.id}>
                        <label
                          className="flex items-start gap-2 text-sm"
                          htmlFor={`${id}-file-${file.id}`}
                        >
                          <Checkbox
                            id={`${id}-file-${file.id}`}
                            disabled={pending}
                            checked={fileIds.includes(file.id)}
                            onCheckedChange={(checked) =>
                              setFileIds((current) =>
                                checked === true
                                  ? [...current, file.id]
                                  : current.filter((id) => id !== file.id),
                              )
                            }
                          />
                          <span className="min-w-0 flex-1 break-all">
                            {file.name}
                          </span>
                          <span className="shrink-0 text-muted-foreground">
                            {formatSize(file.size)}
                          </span>
                        </label>
                      </li>
                    ))}
                  </ul>
                </div>
              ) : (
                <FieldGroup>
                  <Field>
                    <Label htmlFor={`${id}-quality`}>{t("quality")}</Label>
                    <Select
                      value={variant}
                      disabled={pending}
                      onValueChange={setVariant}
                    >
                      <SelectTrigger id={`${id}-quality`} className="w-full">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent position="popper">
                        <SelectGroup>
                          {preview.variants.map((v) => (
                            <SelectItem key={v.id} value={v.id}>
                              {v.height ? `${v.height}p` : t("original")}
                              {v.bandwidth
                                ? ` · ${t("rate", { rate: Math.round(v.bandwidth / 1000) })}`
                                : ""}
                            </SelectItem>
                          ))}
                        </SelectGroup>
                      </SelectContent>
                    </Select>
                  </Field>
                </FieldGroup>
              )}
            </CardContent>
            <CardFooter>
              <Button
                type="button"
                disabled={
                  pending ||
                  (preview.kind === "magnet"
                    ? fileIds.length === 0
                    : !view?.toolsAvailable)
                }
                onClick={() =>
                  void run(async () => {
                    await source.downloadStart(
                      preview.id,
                      variant,
                      preview.kind === "magnet" ? fileIds : [],
                    );
                    if (mounted.current) {
                      setPreview(null);
                      returnToComposer.current = true;
                    }
                  })
                }
              >
                {t("start")}
              </Button>
            </CardFooter>
          </Card>
        ) : null}
      </div>
      {activeTasks.length ? (
        <section
          aria-labelledby={`${id}-active-title`}
          className="flex w-full max-w-3xl min-w-0 flex-col gap-4 border-t pt-6"
        >
          <h2 id={`${id}-active-title`} className="text-base font-medium">
            {t("activeDownloads")}
          </h2>
          <DownloadTaskList
            tasks={activeTasks}
            source={source}
            pending={pending}
            onAction={runAction}
          />
        </section>
      ) : null}
    </div>
  );
}

function DownloadTaskList({
  tasks,
  source,
  pending,
  onAction,
  onReactivate,
  showDate = false,
}: {
  tasks: DownloadTask[];
  source: Bridge;
  pending: boolean;
  onAction: (action: () => Promise<unknown>) => Promise<void>;
  onReactivate?: () => void;
  showDate?: boolean;
}) {
  return (
    <ul className="divide-y">
      {tasks.map((task) => {
        const active = isActiveDownload(task);
        const progress = downloadProgress(task);
        return (
          <li
            key={task.id}
            id={`network-download-${task.id}`}
            tabIndex={-1}
            className="flex flex-col gap-2 py-4 first:pt-0 last:pb-0"
          >
            <p className="break-words text-sm font-medium">
              {task.fileName ?? task.title}
            </p>
            {task.phase !== "completed" ? (
              <p
                className="text-xs text-muted-foreground"
                role={active ? undefined : "status"}
              >
                {t(task.phase)}
              </p>
            ) : null}
            {active || task.phase === "paused" ? (
              <Progress
                value={progress}
                aria-label={`${task.title} · ${t(task.phase)}`}
              />
            ) : null}
            <div className="flex flex-wrap gap-2 text-xs text-muted-foreground">
              {task.kind === "magnet" ? <span>{t("hostedMagnet")}</span> : null}
              {task.initiatedBy === "assistant" ? (
                <span>{t("initiatedByAssistant")}</span>
              ) : null}
              {showDate && Number.isFinite(Date.parse(task.createdAt)) ? (
                <time dateTime={task.createdAt}>
                  {formatStoredDate(task.createdAt)}
                </time>
              ) : null}
              <span>
                {formatSize(task.receivedBytes)}
                {task.kind === "magnet" && task.totalBytes !== null
                  ? ` / ${formatSize(task.totalBytes)}`
                  : ""}
              </span>
              {active && task.totalSegments !== null ? (
                <span>
                  {t("parts", {
                    done: task.completedSegments,
                    total: task.totalSegments,
                  })}
                </span>
              ) : null}
              {active && task.bytesPerSecond > 0 ? (
                <span>
                  {t("speed", {
                    size: formatSize(task.bytesPerSecond),
                  })}
                </span>
              ) : null}
            </div>
            {task.errorCode ? (
              <p className="text-sm text-destructive">
                {downloadError(task.errorCode)}
              </p>
            ) : null}
            <div className="flex flex-wrap gap-2">
              {active && task.kind === "magnet" ? (
                <Button
                  type="button"
                  variant="outline"
                  disabled={pending}
                  onClick={() =>
                    void onAction(() => source.downloadPause(task.id))
                  }
                >
                  {t("pause")}
                </Button>
              ) : null}
              {task.kind === "magnet" && task.phase === "paused" ? (
                <Button
                  type="button"
                  variant="outline"
                  disabled={pending}
                  onClick={() =>
                    void onAction(() => source.downloadResume(task.id))
                  }
                >
                  {t("resume")}
                </Button>
              ) : null}
              {active ||
              (task.kind === "magnet" &&
                ["paused", "failed", "interrupted"].includes(task.phase)) ? (
                <Button
                  type="button"
                  variant="outline"
                  size="default"
                  disabled={pending}
                  onClick={() =>
                    void onAction(() => source.downloadCancel(task.id))
                  }
                >
                  {t("cancel")}
                </Button>
              ) : null}
              {task.retryable ? (
                <Button
                  type="button"
                  variant="outline"
                  size="default"
                  disabled={pending}
                  onClick={() =>
                    void onAction(async () => {
                      await source.downloadRetry(task.id);
                      onReactivate?.();
                    })
                  }
                >
                  {t("retry")}
                </Button>
              ) : null}
              {task.phase === "completed" ? (
                <>
                  <Button
                    type="button"
                    variant="outline"
                    size="default"
                    disabled={pending}
                    onClick={() =>
                      void onAction(() => source.downloadOpen(task.id))
                    }
                  >
                    {t(task.kind === "magnet" ? "openFolder" : "open")}
                  </Button>
                  <Button
                    type="button"
                    variant="ghost"
                    size="default"
                    disabled={pending}
                    onClick={() =>
                      void onAction(() => source.downloadReveal(task.id))
                    }
                  >
                    {t("reveal")}
                  </Button>
                </>
              ) : null}
            </div>
          </li>
        );
      })}
    </ul>
  );
}
