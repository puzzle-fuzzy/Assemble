// 日程卡片：到点提醒、未来安排（重复日程展开七天），以及新建与修改表单。
//
// 界面只摆 Rust 算好的东西：重复的日程展开成哪几场，在 Rust 那边定好。
// 每一次改动都带着看到的版本号；别处改过时 Rust 已经换上最新的名单，这里只提示"再看一眼"。
// 表单交给 Rust 的只有标题、时间与几句备注，没有这台电脑上的任何位置。

import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@assemble/ui/dialog";
import { useAutoRefresh } from "@assemble/ui/hooks/use-auto-refresh";
import { LoadingState } from "@assemble/ui/loading-state";
import { ToggleGroup, ToggleGroupItem } from "@assemble/ui/toggle-group";
import { CalendarClock } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import {
  Empty,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from "@/components/ui/empty";
import { Input } from "@/components/ui/input";
import { type Bridge, toBridgeError } from "@/lib/bridge";
import { uiText, useDesktopTranslation } from "@/lib/i18n";
import { plannerSyncText } from "@/lib/planner-sync";
import { agenda } from "@/lib/planner-text";
import type {
  PlannerAgendaEntry,
  ReminderContent,
  ReminderView,
  ScheduleContent,
  ScheduleView,
  Snapshot,
} from "@/lib/types";
import { PlannerAgendaBrowser } from "@/PlannerAgendaBrowser";
import { type Draft, type Form, PlannerForm } from "@/PlannerForm";
import { PlannerPeople } from "@/PlannerParticipants";
import {
  type Act,
  NotificationRow,
  ReminderRow,
  ScheduleRow,
} from "@/PlannerRows";
import { PlannerScheduleDetail } from "@/PlannerScheduleDetail";

export interface PlannerCardProps {
  source: Bridge;
  snapshot: Snapshot | null;
  onError: (message: string | null) => void;
  active?: boolean;
  mode?: "schedule" | "contacts";
  query?: string;
  onQueryChange: (query: string) => void;
}

/** 这些错误码的意思都是"你看到的是旧的"：表单里留着旧值只会再错一次，不如收起来看最新的。 */
const STALE = new Set(["VERSION_CONFLICT", "INVALID_STATE"]);
interface SessionScope {
  identity: string | null;
}
interface RefreshRequest {
  scope: SessionScope;
  initialSnapshot: Snapshot | null;
  sawRefreshing: boolean;
  sawFetchFailed: boolean;
}

export function PlannerCard({
  source,
  snapshot,
  onError,
  active = true,
  mode = "schedule",
  query = "",
  onQueryChange,
}: PlannerCardProps) {
  useDesktopTranslation();
  const [pending, setPending] = useState(false);
  const [form, setForm] = useState<Form | null>(null);
  const [showForm, setShowForm] = useState(false);
  const [formMode, setFormMode] = useState(mode);
  const editing = showForm && formMode === mode;
  const scheduleForm = form?.kind === "schedule";
  const inlineEditing = editing && !scheduleForm;
  const formTrigger = useRef<HTMLElement | null>(null);
  const newScheduleTrigger = useRef<HTMLButtonElement>(null);
  const [tab, setTab] = useState<"recent" | "calendar" | "year">("calendar");
  const showRecent = mode === "schedule" && tab === "recent";
  const [detail, setDetail] = useState<{
    identity: string;
    mode: typeof mode;
    id: string;
    occurrence?: { startAt: string; endAt?: string; version: number };
  } | null>(null);
  const [peopleRevision, setPeopleRevision] = useState(0);
  function edit(next: Form, trigger?: HTMLElement) {
    formTrigger.current =
      trigger ??
      (document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null);
    setDetail(null);
    setForm(next);
    setFormMode(mode);
    setShowForm(true);
  }
  const signedInAs =
    snapshot?.session.phase === "signedIn"
      ? `${snapshot.session.account.id}:${snapshot.session.device.id}`
      : null;
  const scope = useRef<SessionScope>({ identity: signedInAs });
  if (scope.current.identity !== signedInAs) {
    scope.current = { identity: signedInAs };
  }
  const currentScope = scope.current;
  const requested = useRef<SessionScope | null>(null);
  const request = useRef<RefreshRequest | null>(null);
  const [refreshingScope, setRefreshingScope] = useState<SessionScope | null>(
    null,
  );
  const mounted = useRef(false);
  const planner = snapshot?.planner ?? null;
  const sync = snapshot?.plannerSync;
  const latestSnapshot = useRef({ scope: currentScope, snapshot });
  latestSnapshot.current = { scope: currentScope, snapshot };
  const observing = request.current;
  if (
    observing?.scope === currentScope &&
    snapshot &&
    snapshot !== observing.initialSnapshot
  ) {
    observing.sawRefreshing ||= snapshot.plannerSync.refreshing;
    if (
      !snapshot.plannerSync.refreshing &&
      snapshot.plannerSync.lastError === "fetchFailed" &&
      (observing.sawRefreshing ||
        observing.initialSnapshot?.plannerSync.lastError !== "fetchFailed")
    ) {
      observing.sawFetchFailed = true;
    }
  }
  const refreshing =
    sync?.refreshing === true || refreshingScope === currentScope;

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  useEffect(() => {
    if (scope.current !== currentScope) return;
    request.current = null;
    setRefreshingScope(null);
    setPending(false);
    setForm(null);
    setShowForm(false);
    setTab("calendar");
    setDetail(null);
    setPeopleRevision(0);
  }, [currentScope]);

  const refresh = useCallback(async () => {
    const started = scope.current;
    if (
      !started.identity ||
      sync?.refreshing ||
      request.current?.scope === started
    ) {
      return;
    }
    const operation: RefreshRequest = {
      scope: started,
      initialSnapshot: latestSnapshot.current.snapshot,
      sawRefreshing: false,
      sawFetchFailed: false,
    };
    request.current = operation;
    setRefreshingScope(started);
    try {
      await source.plannerRefresh();
    } catch (error: unknown) {
      const { code } = toBridgeError(error);
      // 抓取失败由 Rust 的同步状态表达；IPC 形状或授权错误仍需要明确提示。
      const latest = latestSnapshot.current;
      const fetchFailed =
        operation.sawFetchFailed &&
        latest.scope === started &&
        latest.snapshot?.plannerSync.lastError === "fetchFailed" &&
        !latest.snapshot.plannerSync.refreshing;
      if (
        mounted.current &&
        scope.current === started &&
        code !== "CANCELLED" &&
        code !== "UNREACHABLE" &&
        !(code === "INVALID_RESPONSE" && fetchFailed)
      ) {
        onError(code);
      }
    } finally {
      if (
        mounted.current &&
        scope.current === started &&
        request.current === operation
      ) {
        request.current = null;
        setRefreshingScope(null);
      }
    }
  }, [source, sync?.refreshing, onError]);

  // 首次读取与 Rust 事件流并行；补偿对账在当前页面自动进行，失败后不要求用户重试。
  useEffect(() => {
    if (!signedInAs || planner || requested.current === currentScope) return;
    requested.current = currentScope;
    if (!sync?.refreshing && !sync?.lastError) void refresh();
  }, [
    signedInAs,
    planner,
    currentScope,
    sync?.refreshing,
    sync?.lastError,
    refresh,
  ]);

  useAutoRefresh(() => refresh(), {
    enabled: active && signedInAs !== null,
    scope: currentScope,
    identity: source,
  });

  // 从托盘的"新建提醒"进来：主窗口打开，直接摆出那张表单。
  const compose = planner?.compose ?? null;
  useEffect(() => {
    if (scope.current === currentScope && compose !== null) {
      setTab("recent");
      setForm({ kind: compose, original: null });
      setFormMode("schedule");
      setShowForm(true);
    }
  }, [compose, currentScope]);

  // 点开了一条系统通知：主窗口打开，滚到那一条并标出来。
  const focused = useRef<HTMLLIElement | null>(null);
  const focus = planner?.focus ?? null;
  useEffect(() => {
    if (focus !== null) {
      setShowForm(false);
      setTab("recent");
      setDetail(null);
    }
  }, [focus]);
  useEffect(() => {
    if (focus === null || !active || editing || mode !== "schedule") return;
    const row = focused.current;
    if (row && typeof row.scrollIntoView === "function")
      row.scrollIntoView({ block: "center" });
  }, [focus, active, editing, mode]);

  if (snapshot == null || snapshot.session.phase !== "signedIn") return null;
  const deviceName = snapshot.session.device.name;
  const sessionIdentity = `${snapshot.session.account.id}:${snapshot.session.device.id}`;

  /** 做一件事；返回稳定错误码，成功时为 null。 */
  const act: Act = async (what) => {
    const started = scope.current;
    setPending(true);
    onError(null);
    try {
      await what();
      return mounted.current && scope.current === started ? null : "CANCELLED";
    } catch (error: unknown) {
      if (!mounted.current || scope.current !== started) return "CANCELLED";
      onError(toBridgeError(error).code);
      return toBridgeError(error).code;
    } finally {
      if (mounted.current && scope.current === started) setPending(false);
    }
  };

  // 收起表单。它是从托盘里摆出来的，就顺便告诉 Rust 不用再摆了。
  async function close() {
    const fromTray = compose !== null;
    setForm(null);
    setShowForm(false);
    if (fromTray) await act(() => source.plannerCompose(null));
  }

  function apply(form: Form, draft: Draft): Promise<unknown> {
    if (form.kind === "schedule") {
      const original = form.original;
      const content: ScheduleContent = {
        title: draft.title,
        startAt: draft.start,
        endAt: draft.end,
        repeat: draft.repeat,
        // 不重复的日程没有截止日；重复的沿用原来的，表单里不改它。
        repeatUntil:
          draft.repeat === "none" ? null : (original?.repeatUntil ?? null),
        remindBefore: draft.remindBefore,
        notes: draft.notes,
        // 地点没改就原样留着（导航用的地址还在）；改了就只剩新写的那一个名字。
        location:
          draft.place === ""
            ? null
            : original?.location?.label === draft.place
              ? original.location
              : { label: draft.place, address: draft.place },
      };
      return original === null
        ? source.scheduleCreate(content)
        : source.scheduleUpdate(original.id, original.version, content);
    }
    const original = form.original;
    const content: ReminderContent = {
      title: draft.title,
      dueAt: draft.start,
      notes: draft.notes,
    };
    return original === null
      ? source.reminderCreate(content)
      : source.reminderUpdate(original.id, original.version, content);
  }

  /** 存好了，或者看到的已经是旧的，就收起表单。 */
  async function save(form: Form, draft: Draft) {
    const code = await act(() => apply(form, draft));
    if (code === null || STALE.has(code)) await close();
  }

  async function removeIt(original: ScheduleView | ReminderView) {
    const code = await act(() =>
      "startAt" in original
        ? source.scheduleDelete(original.id, original.version)
        : source.reminderDelete(original.id, original.version),
    );
    if (code === null || STALE.has(code)) await close();
  }

  function openOccurrence(entry: PlannerAgendaEntry) {
    setDetail({
      identity: sessionIdentity,
      mode,
      id: entry.schedule.id,
      occurrence: {
        startAt: entry.schedule.dateOnly
          ? new Date(new Date(entry.occurrenceAt).getTime() + 8 * 3600000)
              .toISOString()
              .slice(0, 10)
          : entry.occurrenceAt,
        endAt: entry.schedule.dateOnly ? undefined : entry.occurrenceEndAt,
        version: entry.schedule.version,
      },
    });
  }

  function newOnDate(date: string, trigger: HTMLButtonElement) {
    edit({ kind: "schedule", original: null, initialDate: date }, trigger);
  }

  const entries = planner ? agenda(planner, Date.now()) : [];
  const original = form?.original ?? null;
  const needle = query.trim().toLocaleLowerCase();
  const notifications =
    planner?.notifications.filter((item) =>
      `${item.title} ${item.body ?? ""}`.toLocaleLowerCase().includes(needle),
    ) ?? [];
  const shownEntries = entries.filter((entry) => {
    const item = "schedule" in entry ? entry.schedule : entry.reminder;
    return `${item.title} ${item.notes ?? ""} ${"location" in item ? (item.location?.label ?? "") : ""}`
      .toLocaleLowerCase()
      .includes(needle);
  });

  return (
    <Card>
      <CardHeader
        className={
          inlineEditing
            ? "sr-only"
            : "flex flex-row flex-wrap items-center justify-between gap-3"
        }
      >
        <CardTitle className="sr-only">
          {uiText(mode === "contacts" ? "addressBook" : "schedule")}
        </CardTitle>
        {!inlineEditing ? (
          <>
            <Input
              className="w-full sm:w-64"
              aria-label={uiText(
                mode === "contacts"
                  ? "plannerContactSearch"
                  : "searchSchedulesAndReminders",
              )}
              placeholder={uiText("searchEllipsis")}
              value={query}
              onChange={(event) => onQueryChange(event.target.value)}
            />
            <div className="flex max-w-full flex-wrap items-center gap-2">
              {form && formMode === mode && !showForm ? (
                <Button
                  size="default"
                  variant="outline"
                  disabled={pending}
                  onClick={(event) => {
                    formTrigger.current = event.currentTarget;
                    setShowForm(true);
                  }}
                >
                  {uiText("resumeEditing")}
                </Button>
              ) : null}
              {mode === "schedule" ? (
                <Button
                  ref={newScheduleTrigger}
                  size="default"
                  variant="outline"
                  disabled={pending}
                  aria-haspopup="dialog"
                  onClick={(event) =>
                    edit(
                      { kind: "schedule", original: null },
                      event.currentTarget,
                    )
                  }
                >
                  {uiText("newSchedule")}
                </Button>
              ) : null}
            </div>
          </>
        ) : null}
      </CardHeader>
      {snapshot.plannerSync.lastError || !snapshot.plannerSync.lastAppliedAt ? (
        <div className="px-6 pb-4 text-sm">
          <p role="status" aria-live="polite" className="text-muted-foreground">
            {plannerSyncText(
              snapshot.plannerSync.lastError
                ? "autoRetry"
                : refreshing
                  ? "refreshing"
                  : "never",
            )}
          </p>
        </div>
      ) : null}
      {!inlineEditing && mode === "schedule" ? (
        <div className="px-6 pb-4">
          <ToggleGroup
            type="single"
            variant="segmented"
            spacing={1}
            value={tab}
            onValueChange={(value) => {
              if (
                value === "calendar" ||
                value === "recent" ||
                value === "year"
              )
                setTab(value);
            }}
            aria-label={uiText("schedule")}
          >
            {(["calendar", "recent", "year"] as const).map((view) => (
              <ToggleGroupItem key={view} value={view}>
                {uiText(
                  view === "recent"
                    ? "plannerRecent"
                    : view === "calendar"
                      ? "plannerCalendar"
                      : "plannerYear",
                )}
              </ToggleGroupItem>
            ))}
          </ToggleGroup>
        </div>
      ) : null}
      {active && detail?.identity === signedInAs && detail.mode === mode ? (
        <PlannerScheduleDetail
          key={`${signedInAs}:${detail.id}`}
          source={source}
          scheduleId={detail.id}
          occurrence={detail.occurrence}
          onClose={() => setDetail(null)}
          onEdit={(item) => edit({ kind: "schedule", original: item })}
          onChanged={() => {
            setPeopleRevision((value) => value + 1);
            void refresh();
          }}
        />
      ) : null}
      {tab !== "recent" ? (
        <CardContent
          className="@container"
          hidden={inlineEditing || mode !== "schedule"}
        >
          <PlannerAgendaBrowser
            key={`${signedInAs}:${tab}`}
            active={active && mode === "schedule"}
            source={source}
            mode={tab}
            revision={`${planner?.revision ?? ""}:${peopleRevision}`}
            query={query}
            onOpenSchedule={openOccurrence}
            onNewSchedule={newOnDate}
          />
        </CardContent>
      ) : null}
      <CardContent hidden={inlineEditing || mode !== "contacts"}>
        <PlannerAgendaBrowser
          key={`${signedInAs}:contacts`}
          active={active && mode === "contacts"}
          source={source}
          mode="contacts"
          revision={`${planner?.revision ?? ""}:${peopleRevision}`}
          query={query}
          onOpenSchedule={openOccurrence}
          onNewSchedule={newOnDate}
        />
      </CardContent>
      {form ? (
        <PlannerForm
          // 换一张表单就是换一份草稿：重新挂一个，上一张里写的不会带过来。
          key={`${form.kind}:${original?.id ?? "new"}:${form.initialDate ?? ""}`}
          form={form}
          compact={scheduleForm}
          pending={pending}
          onSave={(draft) => save(form, draft)}
          onClose={() => void close()}
          onRemove={original ? () => removeIt(original) : null}
          renderContent={(content) =>
            scheduleForm ? (
              <Dialog
                open={active && editing}
                onOpenChange={(open) => {
                  if (!open && !pending) setShowForm(false);
                }}
              >
                <DialogContent
                  className="@container max-h-[calc(100dvh-2rem)] overflow-y-auto sm:max-w-lg"
                  aria-describedby={undefined}
                  showCloseButton={!pending}
                  onEscapeKeyDown={(event) => {
                    if (pending) event.preventDefault();
                  }}
                  onInteractOutside={(event) => {
                    if (pending) event.preventDefault();
                  }}
                  onCloseAutoFocus={(event) => {
                    const trigger = formTrigger.current?.isConnected
                      ? formTrigger.current
                      : newScheduleTrigger.current;
                    if (active && trigger?.isConnected) {
                      event.preventDefault();
                      trigger.focus();
                    }
                  }}
                >
                  <DialogHeader className="pr-8">
                    <DialogTitle>
                      {uiText(original ? "editSchedule" : "newSchedule")}
                    </DialogTitle>
                  </DialogHeader>
                  {content}
                </DialogContent>
              </Dialog>
            ) : (
              <CardContent hidden={!editing}>{content}</CardContent>
            )
          }
        />
      ) : null}
      {!inlineEditing && showRecent && planner === null && refreshing ? (
        <CardContent>
          <LoadingState
            className="h-32 w-full"
            label={uiText("loadingScheduleEllipsis")}
          />
        </CardContent>
      ) : null}
      {!inlineEditing && showRecent && planner ? (
        <CardContent className="flex flex-col gap-4">
          {shownEntries.length === 0 &&
          notifications.length === 0 &&
          snapshot.plannerSync.lastAppliedAt !== null ? (
            <Empty className="min-h-48">
              <EmptyHeader>
                <EmptyMedia variant="icon">
                  <CalendarClock aria-hidden="true" />
                </EmptyMedia>
                <EmptyTitle>
                  {needle
                    ? uiText("noMatchingItems")
                    : uiText("noUpcomingItemsInTheNextSevenDays")}
                </EmptyTitle>
              </EmptyHeader>
            </Empty>
          ) : null}
          {notifications.length > 0 ? (
            <div className="flex flex-col gap-2">
              <div className="flex items-center justify-between gap-3">
                <h2 className="text-sm font-medium">
                  {uiText("dueReminders")}
                </h2>
                {planner.notifications.length > 1 ? (
                  <Button
                    size="default"
                    variant="ghost"
                    disabled={pending}
                    onClick={() =>
                      void act(() => source.notificationsReadAll())
                    }
                  >
                    {uiText("markAllAsRead")}
                  </Button>
                ) : null}
              </div>
              <ul className="flex flex-col">
                {notifications.map((notification, index) => (
                  <NotificationRow
                    locations={
                      planner.navigation?.find(
                        (binding) =>
                          binding.resource ===
                            (notification.scheduleId
                              ? "schedule"
                              : "reminder") &&
                          binding.id ===
                            (notification.scheduleId ??
                              notification.reminderId),
                      )?.locations
                    }
                    onOpen={(label) => {
                      const id =
                        notification.scheduleId ?? notification.reminderId;
                      if (id)
                        void act(() =>
                          source.openRecordLocation(
                            notification.scheduleId ? "schedule" : "reminder",
                            id,
                            label,
                          ),
                        );
                    }}
                    key={notification.id}
                    separated={index > 0}
                    ref={notification.id === focus ? focused : undefined}
                    notification={notification}
                    reminder={
                      planner.reminders.find(
                        (candidate) => candidate.id === notification.reminderId,
                      ) ?? null
                    }
                    highlighted={notification.id === focus}
                    pending={pending}
                    onRead={() =>
                      void act(() =>
                        source.notificationsRead([notification.id]),
                      )
                    }
                    onDone={(reminder) =>
                      void act(() =>
                        source.reminderDismiss(reminder.id, reminder.version),
                      )
                    }
                  />
                ))}
              </ul>
            </div>
          ) : null}
          {shownEntries.length > 0 ? (
            <div className="flex flex-col gap-2">
              <h2 className="text-sm font-medium">{uiText("upcoming")}</h2>
              <ul className="flex flex-col">
                {shownEntries.map((entry, index) =>
                  "schedule" in entry ? (
                    <ScheduleRow
                      leading={
                        <PlannerPeople
                          contacts={entry.schedule.participants ?? []}
                        />
                      }
                      onOpenDetail={() =>
                        setDetail({
                          identity: sessionIdentity,
                          mode,
                          id: entry.schedule.id,
                        })
                      }
                      locations={
                        planner.navigation?.find(
                          (binding) =>
                            binding.resource === "schedule" &&
                            binding.id === entry.schedule.id,
                        )?.locations
                      }
                      key={entry.key}
                      separated={index > 0}
                      source={source}
                      item={entry.schedule}
                      deviceName={deviceName}
                      pending={pending}
                      act={act}
                      onEdit={edit}
                    />
                  ) : (
                    <ReminderRow
                      locations={
                        planner.navigation?.find(
                          (binding) =>
                            binding.resource === "reminder" &&
                            binding.id === entry.reminder.id,
                        )?.locations
                      }
                      key={entry.key}
                      separated={index > 0}
                      source={source}
                      item={entry.reminder}
                      deviceName={deviceName}
                      pending={pending}
                      act={act}
                      onEdit={edit}
                    />
                  ),
                )}
              </ul>
            </div>
          ) : null}
        </CardContent>
      ) : null}
    </Card>
  );
}
