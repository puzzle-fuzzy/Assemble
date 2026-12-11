import { useDisplayPreferences } from "@assemble/display";
import { Alert, AlertDescription } from "@assemble/ui/alert";
import { Badge } from "@assemble/ui/badge";
import { Button } from "@assemble/ui/button";
import {
  Card,
  CardAction,
  CardContent,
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
import { DisplayPreferencesMenu } from "@assemble/ui/display-preferences";
import { Empty, EmptyHeader, EmptyMedia, EmptyTitle } from "@assemble/ui/empty";
import {
  Field,
  FieldError,
  FieldGroup,
  FieldLabel,
  FieldLegend,
  FieldSet,
} from "@assemble/ui/field";
import {
  InputGroup,
  InputGroupAddon,
  InputGroupInput,
} from "@assemble/ui/input-group";
import {
  Item,
  ItemActions,
  ItemContent,
  ItemDescription,
  ItemFooter,
  ItemGroup,
  ItemMedia,
  ItemTitle,
} from "@assemble/ui/item";
import { Progress } from "@assemble/ui/progress";
import { Separator } from "@assemble/ui/separator";
import { ErrorToast, Toaster } from "@assemble/ui/sonner";
import { Spinner } from "@assemble/ui/spinner";
import { ToggleGroup, ToggleGroupItem } from "@assemble/ui/toggle-group";
import { Download, FileVideo, Globe, Link, Magnet } from "lucide-react";
import { Fragment, useEffect, useRef, useState } from "react";
import {
  type Api,
  active,
  api,
  bytes,
  errorCode,
  fileUrl,
  type Kind,
  kinds,
  type Preview,
  type Task,
  type View,
} from "./lib/api";
import { errorKey, useDownloadsTranslation } from "./lib/i18n";

export function App({ source = api }: { source?: Api }) {
  const { t } = useDownloadsTranslation();
  const { resolvedTheme } = useDisplayPreferences();
  const [view, setView] = useState<View | null>(null);
  const [connecting, setConnecting] = useState(true),
    [expired, setExpired] = useState(false);
  const [connectionError, setConnectionError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const generation = useRef(0);
  const mounted = useRef(true);
  const [kind, setKind] = useState<Kind>("hls");
  const [drafts, setDrafts] = useState<Record<Kind, string>>({
    hls: "",
    bilibili: "",
    douyin: "",
    magnet: "",
  });
  const [page, setPage] = useState("");
  const [preview, setPreview] = useState<Preview | null>(null);
  const [variant, setVariant] = useState("");
  const [selected, setSelected] = useState<number[]>([]);
  const [pending, setPending] = useState<"parse" | "start" | null>(null);
  const [error, setError] = useState<string | null>(null),
    [selectionError, setSelectionError] = useState(false);
  const requestId = useRef("");
  const operation = useRef(false);
  const parseRequest = useRef<AbortController | null>(null);
  function message(code: string | null) {
    return code ? t(errorKey(code)) : null;
  }

  useEffect(() => {
    document.title = `${t("title")} · Assemble`;
  }, [t]);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      parseRequest.current?.abort();
    };
  }, []);
  useEffect(() => {
    void attempt;
    const controller = new AbortController(),
      current = ++generation.current;
    setConnecting(true);
    setExpired(false);
    setConnectionError(null);
    source
      .session(controller.signal)
      .then((next) => {
        if (!controller.signal.aborted && generation.current === current)
          setView(next);
      })
      .catch((failure) => {
        if (!controller.signal.aborted) setConnectionError(errorCode(failure));
      })
      .finally(() => {
        if (!controller.signal.aborted) setConnecting(false);
      });
    return () => controller.abort();
  }, [source, attempt]);
  const expiresAt = view?.expiresAt;
  useEffect(() => {
    if (!expiresAt || expired) return;
    const current = generation.current;
    let live = true;
    const stop = source.subscribe(
      (next) => {
        if (live && current === generation.current) {
          setView(next);
          setConnectionError(null);
        }
      },
      (gone) => {
        if (!live || current !== generation.current) return;
        if (gone) setExpired(true);
        else setConnectionError("networkError");
      },
    );
    return () => {
      live = false;
      stop();
    };
  }, [source, expiresAt, expired]);

  async function parse(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (operation.current || !view || expired) return;
    const current = generation.current;
    operation.current = true;
    setPending("parse");
    setError(null);
    setSelectionError(false);
    setPreview(null);
    const controller = new AbortController();
    parseRequest.current = controller;
    try {
      const next = await source.prepare(
        {
          kind,
          url: drafts[kind].trim(),
          ...(kind === "hls" && page.trim() ? { pageUrl: page.trim() } : {}),
        },
        controller.signal,
      );
      if (
        !mounted.current ||
        controller.signal.aborted ||
        current !== generation.current
      )
        return;
      setPreview(next);
      setVariant(next.variants[0].id);
      setSelected(next.files?.map((file) => file.id) ?? []);
      requestId.current = crypto.randomUUID().replaceAll("-", "");
    } catch (failure) {
      if (
        mounted.current &&
        !controller.signal.aborted &&
        current === generation.current
      )
        setError(errorCode(failure));
    } finally {
      if (current === generation.current) {
        operation.current = false;
        if (mounted.current) setPending(null);
      }
    }
  }
  async function start() {
    if (!preview || operation.current || expired) return;
    if (preview.kind === "magnet" && !selected.length) {
      setSelectionError(true);
      return;
    }
    const current = generation.current;
    operation.current = true;
    setPending("start");
    setError(null);
    try {
      await source.start({
        requestId: requestId.current,
        previewId: preview.id,
        variantId: variant,
        fileIds: selected,
      });
      if (mounted.current && current === generation.current) setPreview(null);
    } catch (failure) {
      if (mounted.current && current === generation.current)
        setError(errorCode(failure));
    } finally {
      if (current === generation.current) {
        operation.current = false;
        if (mounted.current) setPending(null);
      }
    }
  }
  const disabled = connecting || !view || expired || !!pending;
  return (
    <div className="downloads-shell">
      <Toaster theme={resolvedTheme} closeButton />
      <ErrorToast message={message(error)} />
      <ErrorToast message={message(connectionError)} />
      <header className="downloads-header">
        <a
          href="/downloads/"
          className="inline-flex items-center gap-2 font-semibold"
        >
          <Download aria-hidden="true" className="size-5" />
          Assemble
        </a>
        <DisplayPreferencesMenu />
      </header>
      <main className="downloads-workspace">
        <h1 className="downloads-heading">{t("title")}</h1>
        {expired ? (
          <Alert>
            <AlertDescription className="flex flex-wrap items-center justify-between gap-3">
              {t("expired")}
              <Button
                onClick={() => {
                  parseRequest.current?.abort();
                  generation.current++;
                  operation.current = false;
                  setPending(null);
                  setError(null);
                  setView(null);
                  setPreview(null);
                  setAttempt((value) => value + 1);
                }}
              >
                {t("restart")}
              </Button>
            </AlertDescription>
          </Alert>
        ) : null}
        {connecting ? (
          <p role="status" className="text-sm text-muted-foreground">
            {t("connecting")}
          </p>
        ) : !view ? (
          <Button
            variant="outline"
            onClick={() => setAttempt((value) => value + 1)}
          >
            {t("reconnect")}
          </Button>
        ) : null}
        {view && !view.toolsAvailable ? (
          <Alert>
            <AlertDescription>{t("tools")}</AlertDescription>
          </Alert>
        ) : null}
        <div className="downloads-panels">
          <Card>
            <CardHeader className="sr-only">
              <CardTitle>{t("source")}</CardTitle>
            </CardHeader>
            <CardContent>
              <form
                action="/v1/web-downloads/prepare"
                method="post"
                onSubmit={(event) => void parse(event)}
              >
                <FieldGroup>
                  <FieldSet disabled={disabled}>
                    <FieldLegend className="sr-only">{t("source")}</FieldLegend>
                    <ToggleGroup
                      type="single"
                      variant="segmented"
                      spacing={1}
                      value={kind}
                      className="w-full"
                      aria-label={t("source")}
                      onValueChange={(value) => {
                        if (kinds.some((item) => item === value)) {
                          setKind(value as Kind);
                          setPreview(null);
                          setError(null);
                        }
                      }}
                    >
                      {kinds.map((value) => (
                        <ToggleGroupItem
                          className="min-w-0 flex-1"
                          key={value}
                          value={value}
                        >
                          {t(value)}
                        </ToggleGroupItem>
                      ))}
                    </ToggleGroup>
                  </FieldSet>
                  <Field>
                    <FieldLabel htmlFor="download-url">
                      {t(
                        kind === "hls"
                          ? "url_hls"
                          : kind === "magnet"
                            ? "url_magnet"
                            : "url",
                      )}
                    </FieldLabel>
                    <InputGroup>
                      <InputGroupInput
                        id="download-url"
                        name="url"
                        type="text"
                        inputMode="url"
                        autoCapitalize="none"
                        autoCorrect="off"
                        autoComplete="off"
                        spellCheck={false}
                        maxLength={16384}
                        required
                        disabled={disabled}
                        value={drafts[kind]}
                        onKeyDown={(event) => {
                          if (
                            event.key === "Enter" &&
                            event.nativeEvent.isComposing
                          )
                            event.preventDefault();
                        }}
                        onChange={(event) => {
                          setDrafts((values) => ({
                            ...values,
                            [kind]: event.target.value,
                          }));
                          setPreview(null);
                          setError(null);
                        }}
                      />
                      <InputGroupAddon align="inline-start">
                        <Link aria-hidden="true" />
                      </InputGroupAddon>
                    </InputGroup>
                  </Field>
                  {kind === "hls" ? (
                    <Field>
                      <FieldLabel htmlFor="source-page">{t("page")}</FieldLabel>
                      <InputGroup>
                        <InputGroupInput
                          id="source-page"
                          name="pageUrl"
                          type="url"
                          inputMode="url"
                          autoCapitalize="none"
                          autoCorrect="off"
                          spellCheck={false}
                          value={page}
                          maxLength={16384}
                          disabled={disabled}
                          onChange={(event) => {
                            setPage(event.target.value);
                            setPreview(null);
                          }}
                        />
                        <InputGroupAddon align="inline-start">
                          <Globe aria-hidden="true" />
                        </InputGroupAddon>
                      </InputGroup>
                    </Field>
                  ) : null}
                  <div className="flex flex-wrap gap-2">
                    {pending === "parse" ? (
                      <Button
                        type="button"
                        variant="ghost"
                        onClick={() => parseRequest.current?.abort()}
                      >
                        {t("cancel")}
                      </Button>
                    ) : null}
                    <Button
                      type="submit"
                      className="flex-1"
                      disabled={disabled}
                    >
                      {pending === "parse" ? (
                        <Spinner
                          data-icon="inline-start"
                          className="motion-reduce:animate-none"
                          aria-hidden="true"
                          aria-label={undefined}
                        />
                      ) : null}
                      {t(pending === "parse" ? "parsing" : "parse")}
                    </Button>
                  </div>
                </FieldGroup>
              </form>
            </CardContent>
            {preview ? (
              <>
                <Separator />
                <CardContent className="flex min-w-0 flex-col gap-4">
                  <h2 className="[overflow-wrap:anywhere] font-medium">
                    {preview.title}
                  </h2>
                  {preview.kind === "magnet" ? (
                    <FieldSet
                      data-invalid={selectionError}
                      disabled={!!pending}
                    >
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <FieldLegend>{t("files")}</FieldLegend>
                        <Button
                          variant="ghost"
                          type="button"
                          onClick={() => {
                            setSelected(
                              selected.length === preview.files?.length
                                ? []
                                : (preview.files?.map((file) => file.id) ?? []),
                            );
                            setSelectionError(false);
                          }}
                        >
                          {t(
                            selected.length === preview.files?.length
                              ? "none"
                              : "all",
                          )}
                        </Button>
                      </div>
                      <div className="max-h-72 overflow-y-auto rounded-lg border p-3">
                        {preview.files?.map((file) => (
                          <Field
                            key={file.id}
                            orientation="horizontal"
                            className="items-start py-2"
                          >
                            <Checkbox
                              id={`file-${file.id}`}
                              checked={selected.includes(file.id)}
                              aria-invalid={selectionError}
                              onCheckedChange={(checked) => {
                                setSelected((values) =>
                                  checked
                                    ? [...values, file.id]
                                    : values.filter((id) => id !== file.id),
                                );
                                setSelectionError(false);
                              }}
                            />
                            <FieldLabel
                              htmlFor={`file-${file.id}`}
                              className="flex min-w-0 flex-1 flex-wrap items-start justify-between gap-2"
                            >
                              <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">
                                {file.name}
                              </span>
                              <span className="shrink-0 text-muted-foreground">
                                {bytes(file.size)}
                              </span>
                            </FieldLabel>
                          </Field>
                        ))}
                      </div>
                      {selectionError ? (
                        <FieldError role="alert">
                          {t("selectionRequired")}
                        </FieldError>
                      ) : null}
                    </FieldSet>
                  ) : preview.variants.length > 1 ? (
                    <Field>
                      <FieldLabel htmlFor="quality">{t("quality")}</FieldLabel>
                      <Select
                        value={variant}
                        onValueChange={setVariant}
                        disabled={!!pending}
                      >
                        <SelectTrigger id="quality">
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          <SelectGroup>
                            {preview.variants.map((item) => (
                              <SelectItem key={item.id} value={item.id}>
                                {item.height
                                  ? `${item.height}p`
                                  : t("original")}
                                {item.bandwidth
                                  ? ` · ${bytes(item.bandwidth / 8)}/s`
                                  : ""}
                              </SelectItem>
                            ))}
                          </SelectGroup>
                        </SelectContent>
                      </Select>
                    </Field>
                  ) : null}
                </CardContent>
                <CardFooter>
                  <Button
                    className="w-full"
                    disabled={!!pending || expired}
                    onClick={() => void start()}
                  >
                    {t(pending === "start" ? "starting" : "start")}
                  </Button>
                </CardFooter>
              </>
            ) : null}
          </Card>
          <section aria-labelledby="tasks-heading" className="min-w-0">
            <Card className="min-h-72">
              <CardHeader>
                <CardTitle>
                  <h2 id="tasks-heading">{t("tasks")}</h2>
                </CardTitle>
                <CardAction className="self-center text-xs text-muted-foreground">
                  {t("retention")}
                </CardAction>
              </CardHeader>
              {!view?.tasks.length ? (
                <Empty>
                  <EmptyHeader>
                    <EmptyMedia variant="icon">
                      <Download aria-hidden="true" />
                    </EmptyMedia>
                    <EmptyTitle>{t("empty")}</EmptyTitle>
                  </EmptyHeader>
                </Empty>
              ) : (
                <CardContent>
                  <ItemGroup className="gap-0">
                    {view.tasks.map((task, index) => (
                      <Fragment key={task.download.id}>
                        {index ? <Separator /> : null}
                        <TaskRow
                          task={task}
                          source={source}
                          disabled={expired}
                          update={setView}
                        />
                      </Fragment>
                    ))}
                  </ItemGroup>
                </CardContent>
              )}
            </Card>
          </section>
        </div>
      </main>
    </div>
  );
}

function TaskRow({
  task: { download, files },
  source,
  update,
  disabled,
}: {
  task: Task;
  source: Api;
  update: (view: View) => void;
  disabled: boolean;
}) {
  const { t } = useDownloadsTranslation();
  const [pending, setPending] = useState(false),
    [error, setError] = useState<string | null>(null);
  const running = useRef(false),
    mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  const message = (code: string) => t(errorKey(code));
  async function action(name: string) {
    if (running.current) return;
    running.current = true;
    setPending(true);
    setError(null);
    try {
      const next = await source.action(download.id, name);
      if (mounted.current) update(next);
    } catch (failure) {
      if (mounted.current) setError(errorCode(failure));
    } finally {
      running.current = false;
      if (mounted.current) setPending(false);
    }
  }
  const busy = active(download.phase);
  const progress = download.totalBytes
    ? Math.min(
        100,
        Math.max(0, (100 * download.receivedBytes) / download.totalBytes),
      )
    : null;
  return (
    <Item asChild className="items-start gap-3 px-0 py-4">
      <li aria-label={download.fileName ?? download.title}>
        <ErrorToast message={error ? message(error) : null} />
        <ItemMedia variant="icon" className="mt-1">
          {download.kind === "magnet" ? (
            <Magnet aria-hidden="true" />
          ) : (
            <FileVideo aria-hidden="true" />
          )}
        </ItemMedia>
        <ItemContent className="min-w-0 gap-2">
          <ItemTitle className="line-clamp-none [overflow-wrap:anywhere]">
            <h3>
              {files.length === 1
                ? files[0].name
                : (download.fileName ?? download.title)}
            </h3>
          </ItemTitle>
          <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
            <ItemDescription>
              {bytes(download.receivedBytes)}
              {busy && download.totalBytes !== null
                ? ` / ${bytes(download.totalBytes)}`
                : ""}
              {busy && download.bytesPerSecond
                ? ` · ${bytes(download.bytesPerSecond)}/s`
                : ""}
            </ItemDescription>
            <Badge variant="secondary">{t(download.phase)}</Badge>
          </div>
          {busy ? (
            <Progress
              value={progress}
              aria-label={t("progress", { name: download.title })}
            />
          ) : null}
          {download.errorCode ? (
            <p role="alert" className="text-sm text-destructive">
              {message(download.errorCode)}
            </p>
          ) : null}
          {download.phase === "completed" && !files.length ? (
            <p className="text-sm text-muted-foreground">
              {t("fileUnavailable")}
            </p>
          ) : null}
        </ItemContent>
        <ItemActions className="flex-wrap justify-end">
          {download.phase === "completed" && files.length === 1 ? (
            <SaveFile
              taskId={download.id}
              fileId={files[0].id}
              disabled={disabled}
            />
          ) : null}
          {[
            ...(busy && download.kind === "magnet" ? ["pause"] : []),
            ...(busy ? ["cancel"] : []),
            ...(download.phase === "paused" ? ["resume", "cancel"] : []),
            ...(download.retryable ? ["retry"] : []),
          ].map((name) => (
            <Button
              key={name}
              variant="outline"
              disabled={pending || disabled}
              onClick={() => void action(name)}
            >
              {t(name)}
            </Button>
          ))}
        </ItemActions>
        {download.phase === "completed" && files.length > 1 ? (
          <ItemFooter className="flex-col items-stretch pl-7">
            {files.map((file) => (
              <div
                key={file.id}
                className="flex min-w-0 items-center justify-between gap-3"
              >
                <span className="min-w-0 text-sm [overflow-wrap:anywhere]">
                  {file.name}
                </span>
                <SaveFile
                  taskId={download.id}
                  fileId={file.id}
                  disabled={disabled}
                />
              </div>
            ))}
          </ItemFooter>
        ) : null}
      </li>
    </Item>
  );
}

function SaveFile({
  taskId,
  fileId,
  disabled,
}: {
  taskId: string;
  fileId: number;
  disabled: boolean;
}) {
  const { t } = useDownloadsTranslation();
  return (
    <Button asChild variant="outline" disabled={disabled}>
      <a
        aria-disabled={disabled}
        href={disabled ? undefined : fileUrl(taskId, fileId)}
        download
      >
        <Download data-icon="inline-start" aria-hidden="true" />
        {t("save")}
      </a>
    </Button>
  );
}
