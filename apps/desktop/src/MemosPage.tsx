import { Alert, AlertDescription } from "@assemble/ui/alert";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@assemble/ui/alert-dialog";
import { Bubble, BubbleContent } from "@assemble/ui/bubble";
import { Button } from "@assemble/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@assemble/ui/dialog";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@assemble/ui/dropdown-menu";
import {
  Empty,
  EmptyContent,
  EmptyDescription,
  EmptyHeader,
  EmptyTitle,
} from "@assemble/ui/empty";
import { Field, FieldGroup, FieldLabel } from "@assemble/ui/field";
import { useAutoRefresh } from "@assemble/ui/hooks/use-auto-refresh";
import {
  InputGroup,
  InputGroupAddon,
  InputGroupButton,
  InputGroupInput,
  InputGroupTextarea,
} from "@assemble/ui/input-group";
import { LoadingState } from "@assemble/ui/loading-state";
import {
  Message,
  MessageContent,
  MessageFooter,
  MessageGroup,
} from "@assemble/ui/message";
import { ScrollArea } from "@assemble/ui/scroll-area";
import { ErrorToast } from "@assemble/ui/sonner";
import { Textarea } from "@assemble/ui/textarea";
import {
  ArrowUpIcon,
  CopyIcon,
  EllipsisIcon,
  PencilIcon,
  SearchIcon,
  XIcon,
} from "lucide-react";
import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { toast } from "sonner";
import { LocatedText } from "@/LocatedText";
import { toBridgeError } from "@/lib/bridge";
import { useMemoTranslation } from "@/lib/memo-i18n";
import {
  type Memo,
  type MemoBridge,
  type MemoQuery,
  type MemoSummary,
  memoContentFromText,
  validMemoContent,
} from "@/lib/memos";

export function MemosPage({
  source,
  accountId,
  onSignIn,
}: {
  source: MemoBridge;
  accountId: string | null;
  onSignIn: () => void;
}) {
  const { t } = useMemoTranslation();
  if (accountId === null)
    return (
      <Empty>
        <EmptyHeader>
          <EmptyTitle>{t("signIn")}</EmptyTitle>
          <EmptyDescription>{t("privateHint")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button variant="outline" onClick={onSignIn}>
            {t("openAccount")}
          </Button>
        </EmptyContent>
      </Empty>
    );
  return (
    <MemosContent key={accountId} source={source} onAccessFailure={onSignIn} />
  );
}

type Entry = { summary: MemoSummary; memo?: Memo };

async function readEntries(
  source: MemoBridge,
  query: MemoQuery,
  cache: Map<string, Memo>,
  signal: AbortSignal,
) {
  const page = await source.list(query, signal);
  const loaded: Entry[] = [];
  // 列表只含摘要；分批读取原文，不能把 200 字摘要当作整条消息。
  for (let offset = 0; offset < page.items.length; offset += 4) {
    signal.throwIfAborted();
    const batch = await Promise.all(
      page.items.slice(offset, offset + 4).map(async (summary) => {
        try {
          const known = cache.get(summary.id);
          const memo =
            known?.version === summary.version
              ? known
              : await source.get(summary.id, signal);
          return { summary: { ...summary, ...memo }, memo };
        } catch (failure) {
          if (toBridgeError(failure).code === "UNAUTHORIZED") throw failure;
          return { summary };
        }
      }),
    );
    loaded.push(...batch);
  }
  signal.throwIfAborted();
  return { page, loaded };
}
function MemosContent({
  source,
  onAccessFailure,
}: {
  source: MemoBridge;
  onAccessFailure: () => void;
}) {
  const { t, i18n } = useMemoTranslation();
  const prefix = useId();
  const [query, setQuery] = useState({ q: "", page: 1, pageSize: 10 });
  const [search, setSearch] = useState("");
  const [entries, setEntries] = useState<Entry[]>([]);
  const [hasEarlier, setHasEarlier] = useState(false);
  const [revision, setRevision] = useState(0);
  const [pending, setPending] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [listError, setListError] = useState(false);
  const [draft, setDraft] = useState("");
  const [editing, setEditing] = useState<Memo | null>(null);
  const [details, setDetails] = useState<Memo | null>(null);
  const [removing, setRemoving] = useState<MemoSummary | null>(null);
  const requestId = useRef(crypto.randomUUID());
  const cache = useRef(new Map<string, Memo>());
  const trigger = useRef<HTMLElement | null>(null);
  const composer = useRef<HTMLTextAreaElement>(null);
  const scrollArea = useRef<HTMLDivElement>(null);
  const scrollBefore = useRef<{
    height: number;
    top: number;
    append?: boolean;
  } | null>(null);
  const accessFailure = useRef(onAccessFailure);
  const tasks = useRef(new Set<AbortController>());
  const mutationRunning = useRef(false);
  const mutationRevision = useRef(0);
  const loseAccess = useCallback(() => {
    cache.current.clear();
    setEntries([]);
    setDraft("");
    setEditing(null);
    setDetails(null);
    setRemoving(null);
    accessFailure.current();
  }, []);
  useEffect(() => {
    accessFailure.current = onAccessFailure;
  }, [onAccessFailure]);
  useEffect(() => {
    void source;
    return () => {
      for (const task of tasks.current) task.abort();
      cache.current.clear();
    };
  }, [source]);
  useEffect(() => {
    void revision;
    const controller = new AbortController();
    setPending(true);
    setListError(false);
    if (query.page === 1) setEntries([]);
    async function load() {
      try {
        const { page, loaded } = await readEntries(
          source,
          query,
          cache.current,
          controller.signal,
        );
        if (query.page === 1) cache.current.clear();
        for (const entry of loaded)
          if (entry.memo) cache.current.set(entry.memo.id, entry.memo);
        setEntries((previous) => {
          const combined = query.page === 1 ? loaded : [...previous, ...loaded];
          const unique = [
            ...new Map(
              combined.map((entry) => [entry.summary.id, entry]),
            ).values(),
          ];
          return unique;
        });
        setHasEarlier(query.page * query.pageSize < page.total);
      } catch (failure) {
        if (!controller.signal.aborted) {
          if (toBridgeError(failure).code === "UNAUTHORIZED") loseAccess();
          else setListError(true);
        }
      } finally {
        if (!controller.signal.aborted) setPending(false);
      }
    }
    void load();
    return () => controller.abort();
  }, [source, query, revision, loseAccess]);
  useAutoRefresh(
    async (signal) => {
      if (mutationRunning.current) return;
      const started = mutationRevision.current;
      try {
        const loaded: Entry[] = [];
        let hasMore = false;
        // 已展开的旧消息也一并对账，不因自动同步退回第一页。
        for (let page = 1; page <= query.page; page++) {
          const result = await readEntries(
            source,
            { ...query, page },
            cache.current,
            signal,
          );
          loaded.push(...result.loaded);
          hasMore = page * query.pageSize < result.page.total;
          if (!hasMore) break;
        }
        if (
          signal.aborted ||
          mutationRunning.current ||
          mutationRevision.current !== started
        )
          return;
        const view = viewport();
        scrollBefore.current =
          view && view.scrollHeight - view.scrollTop - view.clientHeight > 48
            ? { height: view.scrollHeight, top: view.scrollTop, append: true }
            : null;
        cache.current.clear();
        for (const entry of loaded)
          if (entry.memo) cache.current.set(entry.memo.id, entry.memo);
        setEntries([
          ...new Map(loaded.map((entry) => [entry.summary.id, entry])).values(),
        ]);
        setHasEarlier(hasMore);
        setListError(false);
      } catch (failure) {
        if (!signal.aborted) {
          if (toBridgeError(failure).code === "UNAUTHORIZED") loseAccess();
          else setListError(true);
        }
      }
    },
    {
      enabled: !pending && !busy,
      scope: query,
      identity: source,
      resources: ["memos"],
      failed: listError,
    },
  );
  function viewport() {
    return scrollArea.current?.querySelector<HTMLElement>(
      '[data-slot="scroll-area-viewport"]',
    );
  }
  useLayoutEffect(() => {
    // 自动收到新消息时也核对滚动锚点；用户向上阅读时保留位置。
    void entries;
    if (pending || listError) return;
    const view = scrollArea.current?.querySelector<HTMLElement>(
      '[data-slot="scroll-area-viewport"]',
    );
    if (!view) return;
    const before = scrollBefore.current;
    view.scrollTop = before
      ? before.top + (before.append ? 0 : view.scrollHeight - before.height)
      : view.scrollHeight;
    scrollBefore.current = null;
  }, [pending, listError, entries]);
  function captureFocus() {
    trigger.current =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;
  }
  function restoreFocus(event: Event) {
    event.preventDefault();
    if (trigger.current?.isConnected) trigger.current.focus();
    else composer.current?.focus();
  }
  async function action<T>(
    operation: (signal: AbortSignal) => Promise<T>,
    done: (value: T) => void,
    copy = false,
  ) {
    if (!copy && mutationRunning.current) return;
    if (!copy) {
      mutationRevision.current++;
      mutationRunning.current = true;
      setBusy(true);
    }
    const controller = new AbortController();
    tasks.current.add(controller);
    setError(null);
    try {
      const value = await operation(controller.signal);
      if (!controller.signal.aborted) done(value);
    } catch (failure) {
      if (!controller.signal.aborted) {
        const code = toBridgeError(failure).code;
        if (code === "UNAUTHORIZED") loseAccess();
        else
          setError(
            code === "VERSION_CONFLICT"
              ? "conflict"
              : code === "NOT_FOUND"
                ? "notFound"
                : copy
                  ? "copyFailed"
                  : "failed",
          );
      }
    } finally {
      tasks.current.delete(controller);
      if (!copy) {
        mutationRunning.current = false;
        if (!controller.signal.aborted) setBusy(false);
      }
    }
  }
  function reload() {
    scrollBefore.current = null;
    setQuery((previous) => ({ ...previous, page: 1 }));
    setRevision((value) => value + 1);
  }
  function copy(id: string) {
    void action(
      (signal) => source.copy(id, signal),
      () => toast.success(t("copied")),
      true,
    );
  }
  function open(memo: MemoSummary, edit: boolean) {
    if (edit) captureFocus();
    void action(
      (signal) => source.get(memo.id, signal),
      (value) => {
        if (edit) {
          setEditing(value);
          setDraft(value.text);
          requestId.current = crypto.randomUUID();
          composer.current?.focus();
        } else setDetails(value);
      },
    );
  }
  function save() {
    const content = memoContentFromText(draft, editing?.title);
    if (!validMemoContent(content)) {
      setError("composerInvalid");
      return;
    }
    void action(
      (signal) =>
        editing
          ? source.update(editing.id, editing.version, content, signal)
          : source.create(content, requestId.current, signal),
      (memo) => {
        cache.current.set(memo.id, memo);
        setDraft("");
        setEditing(null);
        requestId.current = crypto.randomUUID();
        setSearch("");
        setQuery((previous) => ({ ...previous, q: "", page: 1 }));
        scrollBefore.current = null;
        setRevision((value) => value + 1);
        composer.current?.focus();
      },
    );
  }
  const language = i18n.resolvedLanguage || i18n.language;
  const time = (value: string, compact = false) => (
    <time
      dateTime={value}
      title={new Intl.DateTimeFormat(language, {
        dateStyle: "medium",
        timeStyle: "short",
      }).format(new Date(value))}
    >
      {new Intl.DateTimeFormat(
        language,
        compact && new Date(value).toDateString() === new Date().toDateString()
          ? { timeStyle: "short" }
          : compact
            ? {
                month: "short",
                day: "numeric",
                hour: "2-digit",
                minute: "2-digit",
              }
            : { dateStyle: "medium", timeStyle: "short" },
      ).format(new Date(value))}
    </time>
  );
  const label = (name: string, title: string) =>
    `${name}${language.startsWith("zh") ? "：" : ": "}${title}`;
  return (
    <div className="flex h-full min-h-0 min-w-0 flex-col">
      <ErrorToast message={error ? t(error) : null} />
      <div className="mx-auto flex w-full max-w-3xl shrink-0 items-center gap-2 px-4 pb-3">
        <search className="min-w-0 flex-1" aria-label={t("searchLabel")}>
          <form
            onSubmit={(event) => {
              event.preventDefault();
              scrollBefore.current = null;
              setQuery((previous) => ({
                ...previous,
                q: search.trim(),
                page: 1,
              }));
            }}
          >
            <FieldGroup>
              <Field>
                <FieldLabel className="sr-only" htmlFor={`${prefix}-search`}>
                  {t("searchLabel")}
                </FieldLabel>
                <InputGroup>
                  <InputGroupInput
                    id={`${prefix}-search`}
                    type="search"
                    maxLength={200}
                    value={search}
                    placeholder={t("searchPlaceholder")}
                    onChange={(event) => setSearch(event.target.value)}
                  />
                  <InputGroupAddon align="inline-end">
                    <InputGroupButton
                      type="submit"
                      size="icon-xs"
                      aria-label={t("search")}
                      title={t("search")}
                    >
                      <SearchIcon />
                    </InputGroupButton>
                  </InputGroupAddon>
                </InputGroup>
              </Field>
            </FieldGroup>
          </form>
        </search>
      </div>
      <ScrollArea ref={scrollArea} className="min-h-0 flex-1">
        <div className="mx-auto flex w-full max-w-3xl flex-col gap-6 px-4 py-3">
          {listError ? (
            <Alert>
              <AlertDescription className="flex flex-wrap items-center gap-3">
                {t("error")}
                <Button
                  variant="outline"
                  onClick={() => setRevision((value) => value + 1)}
                >
                  {t("retry")}
                </Button>
              </AlertDescription>
            </Alert>
          ) : null}
          {hasEarlier && !listError ? (
            <Button
              className="self-center"
              variant="ghost"
              disabled={pending}
              onClick={() => {
                const view = viewport();
                scrollBefore.current = view
                  ? { height: view.scrollHeight, top: view.scrollTop }
                  : null;
                setQuery((previous) => ({
                  ...previous,
                  page: previous.page + 1,
                }));
              }}
            >
              {t("loadEarlier")}
            </Button>
          ) : null}
          {pending ? (
            <LoadingState className="h-20 w-full" label={t("loading")} />
          ) : null}
          {!pending && !listError && entries.length === 0 ? (
            <Empty className="min-h-48">
              <EmptyHeader>
                <EmptyTitle>{t(query.q ? "noMatches" : "empty")}</EmptyTitle>
              </EmptyHeader>
            </Empty>
          ) : null}
          <MessageGroup
            role="list"
            aria-label={t("conversation")}
            aria-busy={pending}
            className="gap-6"
          >
            {[...entries].reverse().map(({ summary, memo }) => (
              <Message key={summary.id} align="end" role="listitem">
                <MessageContent>
                  <Bubble align="end" variant="muted">
                    <BubbleContent className="whitespace-pre-wrap [overflow-wrap:anywhere]">
                      {memo ? (
                        memo.text
                      ) : (
                        <div className="flex flex-wrap items-center gap-2">
                          {t("messageLoadFailed")}
                          <Button
                            variant="outline"
                            size="sm"
                            disabled={busy}
                            onClick={() =>
                              void action(
                                (signal) => source.get(summary.id, signal),
                                (value) => {
                                  cache.current.set(value.id, value);
                                  setEntries((previous) =>
                                    previous.map((entry) =>
                                      entry.summary.id === value.id
                                        ? {
                                            summary: { ...value, preview: "" },
                                            memo: value,
                                          }
                                        : entry,
                                    ),
                                  );
                                },
                              )
                            }
                          >
                            {t("retry")}
                          </Button>
                        </div>
                      )}
                    </BubbleContent>
                  </Bubble>
                  <MessageFooter className="gap-1">
                    <span className="mr-1">
                      {time(summary.updatedAt, true)}
                    </span>
                    <Button
                      variant="ghost"
                      size="icon-xs"
                      aria-label={label(t("copy"), summary.title)}
                      title={t("copy")}
                      onClick={() => copy(summary.id)}
                    >
                      <CopyIcon />
                    </Button>
                    <Button
                      variant="ghost"
                      size="icon-xs"
                      disabled={busy || Boolean(editing) || Boolean(draft)}
                      aria-label={label(t("edit"), summary.title)}
                      title={t("edit")}
                      onClick={() => open(summary, true)}
                    >
                      <PencilIcon />
                    </Button>
                    <DropdownMenu>
                      <DropdownMenuTrigger asChild>
                        <Button
                          variant="ghost"
                          size="icon-xs"
                          disabled={busy}
                          aria-label={label(t("moreActions"), summary.title)}
                          title={t("moreActions")}
                          onFocus={captureFocus}
                        >
                          <EllipsisIcon />
                        </Button>
                      </DropdownMenuTrigger>
                      <DropdownMenuContent align="end">
                        <DropdownMenuGroup>
                          <DropdownMenuItem
                            disabled={busy}
                            onSelect={() => open(summary, false)}
                          >
                            {t("details")}
                          </DropdownMenuItem>
                          <DropdownMenuItem
                            variant="destructive"
                            disabled={busy || editing?.id === summary.id}
                            onSelect={() => {
                              setError(null);
                              setRemoving(summary);
                            }}
                          >
                            {t("remove")}
                          </DropdownMenuItem>
                        </DropdownMenuGroup>
                      </DropdownMenuContent>
                    </DropdownMenu>
                  </MessageFooter>
                </MessageContent>
              </Message>
            ))}
          </MessageGroup>
        </div>
      </ScrollArea>
      <form
        aria-label={t("composer")}
        className="mx-auto w-full max-w-3xl shrink-0 px-4 pt-3 pb-4"
        onSubmit={(event) => {
          event.preventDefault();
          save();
        }}
      >
        <FieldGroup>
          <Field>
            <FieldLabel className="sr-only" htmlFor={`${prefix}-text`}>
              {t("text")}
            </FieldLabel>
            <InputGroup>
              <InputGroupTextarea
                ref={composer}
                id={`${prefix}-text`}
                value={draft}
                rows={2}
                className="field-sizing-content max-h-48 min-h-20"
                placeholder={t("composerPlaceholder")}
                readOnly={busy}
                aria-invalid={error === "composerInvalid" || undefined}
                onChange={(event) => {
                  setDraft(event.target.value);
                  requestId.current = crypto.randomUUID();
                  setError(null);
                }}
                onKeyDown={(event) => {
                  if (event.key !== "Enter" || event.shiftKey) return;
                  event.preventDefault();
                  // 输入法确认候选词不能触发发送；229 兼容 Safari 的组合事件顺序。
                  if (
                    event.nativeEvent.isComposing ||
                    event.nativeEvent.keyCode === 229
                  )
                    return;
                  if (!busy) event.currentTarget.form?.requestSubmit();
                }}
              />
              <InputGroupAddon align="block-end">
                {editing ? (
                  <>
                    <span className="min-w-0 truncate text-xs">
                      {t("editing")}
                    </span>
                    <InputGroupButton
                      size="icon-xs"
                      disabled={busy}
                      aria-label={t("cancel")}
                      title={t("cancel")}
                      onClick={() => {
                        setEditing(null);
                        setDraft("");
                        setError(null);
                        requestId.current = crypto.randomUUID();
                        composer.current?.focus();
                      }}
                    >
                      <XIcon />
                    </InputGroupButton>
                  </>
                ) : null}
                {draft.length > 90_000 ? (
                  <span className="text-xs tabular-nums">
                    {draft.length.toLocaleString(language)} / 100,000
                  </span>
                ) : null}
                <InputGroupButton
                  type="submit"
                  size="icon-sm"
                  variant="default"
                  className="ml-auto rounded-full"
                  disabled={busy || !draft.trim()}
                  aria-label={t(busy ? "saving" : editing ? "save" : "send")}
                  title={t(editing ? "save" : "send")}
                >
                  <ArrowUpIcon />
                </InputGroupButton>
              </InputGroupAddon>
            </InputGroup>
          </Field>
        </FieldGroup>
      </form>
      <Dialog
        open={details !== null}
        onOpenChange={(value) => {
          if (!value) setDetails(null);
        }}
      >
        <DialogContent
          className="max-h-[85svh] overflow-y-auto sm:max-w-2xl"
          onCloseAutoFocus={restoreFocus}
        >
          <DialogHeader>
            <DialogTitle>{details?.title}</DialogTitle>
            <DialogDescription>
              {details && time(details.updatedAt)}
            </DialogDescription>
          </DialogHeader>
          <FieldGroup>
            <Field>
              {details?.locations?.length && source.openLocation ? (
                <>
                  <FieldLabel asChild>
                    <span>{t("text")}</span>
                  </FieldLabel>
                  <div className="min-h-52 whitespace-pre-wrap break-words text-sm">
                    <LocatedText
                      text={details.text}
                      locations={details.locations}
                      onOpen={(label) => {
                        const openLocation = source.openLocation;
                        if (openLocation)
                          void action(
                            () => openLocation(details.id, label),
                            () => {},
                          );
                      }}
                    />
                  </div>
                </>
              ) : (
                <>
                  <FieldLabel htmlFor={`${prefix}-read`}>
                    {t("text")}
                  </FieldLabel>
                  <Textarea
                    id={`${prefix}-read`}
                    readOnly
                    rows={12}
                    className="min-h-52 whitespace-pre-wrap"
                    value={details?.text ?? ""}
                  />
                </>
              )}
            </Field>
          </FieldGroup>
          <DialogFooter>
            <Button variant="outline" onClick={() => setDetails(null)}>
              {t("close")}
            </Button>
            <Button
              onClick={() => {
                if (details) copy(details.id);
              }}
            >
              {t("copy")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
      <AlertDialog
        open={removing !== null}
        onOpenChange={(value) => {
          if (!value && !busy) {
            setRemoving(null);
            setError(null);
          }
        }}
      >
        <AlertDialogContent onCloseAutoFocus={restoreFocus}>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("removeTitle")}</AlertDialogTitle>
            <AlertDialogDescription>
              {removing?.title} — {t("removeDescription")}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={busy}>{t("cancel")}</AlertDialogCancel>
            <AlertDialogAction
              disabled={busy}
              onClick={(event) => {
                event.preventDefault();
                if (removing)
                  void action(
                    (signal) =>
                      source.remove(removing.id, removing.version, signal),
                    () => {
                      setRemoving(null);
                      reload();
                    },
                  );
              }}
            >
              {t("remove")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
