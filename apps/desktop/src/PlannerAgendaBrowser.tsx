import { Calendar } from "@assemble/ui/calendar";
import { LoadingState } from "@assemble/ui/loading-state";
import { ChevronLeft, ChevronRight } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { type Bridge, BridgeError, toBridgeError } from "@/lib/bridge";
import { uiText, useDesktopTranslation } from "@/lib/i18n";
import {
  localCalendarDate,
  plannerCalendar,
  plannerYearRange,
} from "@/lib/planner-calendar";
import { clock } from "@/lib/planner-text";
import type { PlannerAgendaEntry, PlannerContact } from "@/lib/types";
import { cn } from "@/lib/utils";
import { PlannerPeople } from "@/PlannerParticipants";

/** 一年查询耗尽分页后才发布；中途变更时整批重读，不混合两个修订的名单。 */
export async function loadPlannerYear(
  source: Bridge,
  year: number,
  contactId?: string,
  cancelled: () => boolean = () => false,
): Promise<PlannerAgendaEntry[]> {
  for (let attempt = 0; ; attempt++) {
    try {
      const entries: PlannerAgendaEntry[] = [];
      let cursor: string | undefined;
      let revision: string | undefined;
      const cursors = new Set<string>();
      do {
        if (cancelled()) return [];
        const page = await source.plannerAgenda({
          ...plannerYearRange(year),
          kind: "schedule",
          ...(contactId ? { contactId } : {}),
          ...(cursor ? { cursor } : {}),
        });
        if (cancelled()) return [];
        if (revision !== undefined && revision !== page.revision)
          throw new BridgeError("QUERY_STALE", "planner revision changed");
        revision = page.revision;
        entries.push(...page.entries);
        cursor = page.nextCursor ?? undefined;
        if (cursor && cursors.has(cursor)) throw new Error("INVALID_RESPONSE");
        if (cursor) cursors.add(cursor);
      } while (cursor);
      return [
        ...new Map(
          entries.map((entry) => [
            `${entry.schedule.id}:${entry.occurrenceAt}`,
            entry,
          ]),
        ).values(),
      ];
    } catch (error: unknown) {
      const code = toBridgeError(error).code;
      if (
        attempt === 0 &&
        (code === "INVALID_CURSOR" || code === "QUERY_STALE")
      )
        continue;
      throw error;
    }
  }
}

export function PlannerAgendaBrowser({
  source,
  mode,
  revision,
  query,
  onOpenSchedule,
  onNewSchedule,
}: {
  source: Bridge;
  mode: "year" | "contacts" | "calendar";
  revision: string;
  query: string;
  onOpenSchedule: (entry: PlannerAgendaEntry) => void;
  onNewSchedule: (date: string) => void;
}) {
  const { i18n } = useDesktopTranslation();
  const locale = i18n.resolvedLanguage === "en" ? "en" : "zh-CN";
  const today = new Date();
  const todayKey = localCalendarDate(today);
  const [year, setYear] = useState(today.getFullYear());
  const [month, setMonth] = useState(today.getMonth());
  const [contacts, setContacts] = useState<PlannerContact[]>([]);
  const [contactId, setContactId] = useState<string>();
  const [contactsLoading, setContactsLoading] = useState(mode === "contacts");
  const [contactsFailed, setContactsFailed] = useState(false);
  const [entries, setEntries] = useState<PlannerAgendaEntry[]>([]);
  const [loading, setLoading] = useState(true);
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const [selectedDate, setSelectedDate] = useState<string>();
  const [focusedDate, setFocusedDate] = useState<string>();
  const grid = useRef<HTMLTableElement>(null);

  // biome-ignore lint/correctness/useExhaustiveDependencies: 重试和日程修订都要求重新读取联系人名单。
  useEffect(() => {
    if (mode !== "contacts") return;
    let active = true;
    setContactsLoading(true);
    setContactsFailed(false);
    void source.plannerContacts().then(
      (all) => {
        if (!active) return;
        setContacts(all);
        setContactsLoading(false);
      },
      () => {
        if (!active) return;
        setContactsFailed(true);
        setContactsLoading(false);
      },
    );
    return () => {
      active = false;
    };
  }, [source, mode, attempt, revision]);

  // biome-ignore lint/correctness/useExhaustiveDependencies: 查询范围相同，重试或修订变化仍须重新读取整批分页。
  useEffect(() => {
    if (mode === "contacts" && !contactId) {
      setLoading(false);
      return;
    }
    let active = true;
    setLoading(true);
    setFailed(false);
    setEntries([]);
    void loadPlannerYear(
      source,
      year,
      mode === "contacts" ? contactId : undefined,
      () => !active,
    ).then(
      (all) => {
        if (!active) return;
        setEntries(all);
        setLoading(false);
      },
      () => {
        if (active) {
          setFailed(true);
          setLoading(false);
        }
      },
    );
    return () => {
      active = false;
    };
  }, [source, year, contactId, mode, revision, attempt]);

  const needle = query.trim().toLocaleLowerCase();
  const visible = entries.filter((entry) =>
    `${entry.schedule.title} ${entry.schedule.location?.label ?? ""} ${(entry.schedule.participants ?? []).map((person) => person.name).join(" ")}`
      .toLocaleLowerCase()
      .includes(needle),
  );
  const { weeks, months } = plannerCalendar(year, visible);
  const days = weeks.flat().filter((day) => day !== null);
  const shownDays =
    mode === "calendar" ? days.filter((day) => day.month === month) : days;
  const activeDay =
    shownDays.find((day) => day.date === selectedDate) ??
    (mode === "calendar"
      ? shownDays.find((day) => day.date === todayKey)
      : undefined) ??
    shownDays.find((day) => day.date >= todayKey && day.entries.length) ??
    [...shownDays].reverse().find((day) => day.entries.length) ??
    shownDays.find((day) => day.date === todayKey) ??
    shownDays[0];
  const formatDay = (date: string) =>
    new Intl.DateTimeFormat(locale, {
      year: "numeric",
      month: "long",
      day: "numeric",
    }).format(new Date(`${date}T12:00:00`));
  const activeContact = contacts.find((person) => person.id === contactId);

  return (
    <div className="flex flex-col gap-4">
      {mode === "contacts" ? (
        <section
          aria-label={uiText("plannerContacts")}
          className="flex flex-col gap-2"
        >
          {contactsLoading ? (
            <LoadingState label={uiText("loadingScheduleEllipsis")} />
          ) : contactsFailed ? (
            <p role="alert">{uiText("plannerContactLoadFailed")}</p>
          ) : contacts.length ? (
            <div className="flex flex-wrap gap-2">
              {contacts
                .filter((person) =>
                  person.name.toLocaleLowerCase().includes(needle),
                )
                .map((person) => (
                  <Button
                    key={person.id}
                    variant={person.id === contactId ? "default" : "outline"}
                    aria-pressed={person.id === contactId}
                    onClick={() => {
                      setContactId(person.id);
                      setSelectedDate(undefined);
                      setFocusedDate(undefined);
                    }}
                  >
                    {person.name}
                  </Button>
                ))}
            </div>
          ) : (
            <p className="text-sm text-muted-foreground">
              {uiText("plannerNoContacts")}
            </p>
          )}
          {contactsFailed ? (
            <Button
              variant="outline"
              onClick={() => setAttempt((value) => value + 1)}
            >
              {uiText("plannerRetry")}
            </Button>
          ) : null}
        </section>
      ) : null}
      {mode !== "contacts" || contactId ? (
        <>
          <div className="flex flex-wrap items-center justify-between gap-3">
            {mode === "calendar" ? (
              <Button
                variant="outline"
                size="sm"
                onClick={() => {
                  setYear(today.getFullYear());
                  setMonth(today.getMonth());
                  setSelectedDate(todayKey);
                }}
              >
                {uiText("plannerToday")}
              </Button>
            ) : null}
            {mode !== "calendar" ? (
              <div className="flex items-center gap-2">
                <Button
                  size="icon"
                  variant="outline"
                  aria-label={uiText("plannerPreviousYear")}
                  disabled={year <= 1}
                  onClick={() => {
                    setYear((value) => value - 1);
                    setSelectedDate(undefined);
                    setFocusedDate(undefined);
                  }}
                >
                  <ChevronLeft />
                </Button>
                <Input
                  className="w-24"
                  type="number"
                  min={1}
                  max={9998}
                  aria-label={uiText("plannerYearLabel")}
                  value={year}
                  onChange={(event) => {
                    const next = Number(event.target.value);
                    if (Number.isInteger(next) && next >= 1 && next <= 9998) {
                      setYear(next);
                      setSelectedDate(undefined);
                      setFocusedDate(undefined);
                    }
                  }}
                />
                <Button
                  size="icon"
                  variant="outline"
                  aria-label={uiText("plannerNextYear")}
                  disabled={year >= 9998}
                  onClick={() => {
                    setYear((value) => value + 1);
                    setSelectedDate(undefined);
                    setFocusedDate(undefined);
                  }}
                >
                  <ChevronRight />
                </Button>
                {activeContact ? (
                  <PlannerPeople contacts={[activeContact]} />
                ) : null}
              </div>
            ) : null}
            {!loading && !failed ? (
              <p className="text-sm text-muted-foreground">
                {uiText("plannerOccurrenceCount")}{" "}
                {mode === "calendar"
                  ? new Set(
                      shownDays.flatMap((day) =>
                        day.entries.map(
                          (entry) =>
                            `${entry.schedule.id}:${entry.occurrenceAt}`,
                        ),
                      ),
                    ).size
                  : visible.length}
              </p>
            ) : null}
          </div>
          {loading ? (
            <LoadingState
              className="h-32"
              label={uiText("loadingScheduleEllipsis")}
            />
          ) : failed ? (
            <div role="alert" className="flex flex-col gap-2">
              <p>{uiText("plannerLoadFailed")}</p>
              <Button
                variant="outline"
                onClick={() => setAttempt((value) => value + 1)}
              >
                {uiText("plannerRetry")}
              </Button>
            </div>
          ) : (
            <>
              {mode === "calendar" ? (
                <Calendar
                  mode="single"
                  required
                  showOutsideDays={false}
                  className="w-full max-w-lg [--cell-size:--spacing(10)]"
                  month={new Date(year, month, 1)}
                  selected={
                    activeDay
                      ? new Date(`${activeDay.date}T12:00:00`)
                      : undefined
                  }
                  onMonthChange={(date) => {
                    setYear(date.getFullYear());
                    setMonth(date.getMonth());
                    setSelectedDate(localCalendarDate(date));
                    setFocusedDate(undefined);
                  }}
                  onSelect={(date) => setSelectedDate(localCalendarDate(date))}
                  labels={{
                    labelPrevious: () => uiText("plannerPreviousMonth"),
                    labelNext: () => uiText("plannerNextMonth"),
                    labelDayButton: (date) =>
                      `${formatDay(localCalendarDate(date))} · ${uiText(days.find((day) => day.date === localCalendarDate(date))?.entries.length ? "plannerHasSchedules" : "plannerWithoutSchedules")}`,
                  }}
                  formatters={{
                    formatCaption: (date) =>
                      new Intl.DateTimeFormat(locale, {
                        year: "numeric",
                        month: "long",
                      }).format(date),
                    formatWeekdayName: (date) =>
                      new Intl.DateTimeFormat(locale, {
                        weekday: "short",
                      }).format(date),
                  }}
                  modifiers={{
                    planned: (date) =>
                      Boolean(
                        days.find((day) => day.date === localCalendarDate(date))
                          ?.entries.length,
                      ),
                  }}
                  modifiersClassNames={{
                    planned:
                      "after:pointer-events-none after:absolute after:bottom-0.5 after:left-1/2 after:z-20 after:size-1 after:-translate-x-1/2 after:rounded-full after:bg-emerald-600 dark:after:bg-emerald-400",
                  }}
                />
              ) : (
                <div className="overflow-x-auto pb-2">
                  <table
                    ref={grid}
                    aria-label={uiText("plannerYear")}
                    className="w-max border-separate border-spacing-1 text-xs text-muted-foreground"
                  >
                    <thead>
                      <tr>
                        <th>
                          <span className="sr-only">
                            {uiText("plannerChooseDay")}
                          </span>
                        </th>
                        {months.map((month) => (
                          <th
                            key={month.month}
                            scope="colgroup"
                            colSpan={month.span}
                            className="text-left font-normal"
                          >
                            {new Intl.DateTimeFormat(locale, {
                              month: "short",
                            }).format(new Date(2024, month.month, 1))}
                          </th>
                        ))}
                      </tr>
                    </thead>
                    <tbody>
                      {[0, 1, 2, 3, 4, 5, 6].map((weekday) => (
                        <tr key={weekday}>
                          <th scope="row" className="pr-1 font-normal">
                            {new Intl.DateTimeFormat(locale, {
                              weekday: "narrow",
                            }).format(new Date(2024, 0, 7 + weekday))}
                          </th>
                          {weeks.map((week, index) => {
                            const day = week[weekday];
                            return (
                              <td
                                key={week.find((item) => item !== null)?.date}
                              >
                                {day ? (
                                  <button
                                    type="button"
                                    data-planner-date={day.date}
                                    aria-label={`${formatDay(day.date)} · ${uiText(day.entries.length ? "plannerHasSchedules" : "plannerWithoutSchedules")}`}
                                    title={`${formatDay(day.date)} · ${day.entries.length}`}
                                    aria-current={
                                      day.date === todayKey ? "date" : undefined
                                    }
                                    aria-pressed={day.date === activeDay?.date}
                                    tabIndex={
                                      day.date ===
                                      (focusedDate ?? activeDay?.date)
                                        ? 0
                                        : -1
                                    }
                                    className={cn(
                                      "block size-3 rounded-xs outline-offset-2 focus-visible:outline-2 focus-visible:outline-ring",
                                      day.entries.length
                                        ? "bg-emerald-600 dark:bg-emerald-400"
                                        : "bg-muted",
                                      day.date === activeDay?.date &&
                                        "ring-1 ring-foreground",
                                    )}
                                    onFocus={() => setFocusedDate(day.date)}
                                    onClick={() => setSelectedDate(day.date)}
                                    onKeyDown={(event) => {
                                      const offset = {
                                        ArrowUp: -1,
                                        ArrowDown: 1,
                                        ArrowLeft: -7,
                                        ArrowRight: 7,
                                      }[event.key];
                                      const destination =
                                        event.key === "Home"
                                          ? days[0]
                                          : event.key === "End"
                                            ? days.at(-1)
                                            : offset === undefined
                                              ? undefined
                                              : weeks.flat()[
                                                  index * 7 + weekday + offset
                                                ];
                                      if (destination) {
                                        event.preventDefault();
                                        grid.current
                                          ?.querySelector<HTMLButtonElement>(
                                            `[data-planner-date="${destination.date}"]`,
                                          )
                                          ?.focus();
                                      }
                                    }}
                                  />
                                ) : null}
                              </td>
                            );
                          })}
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}
              {activeDay ? (
                <section
                  aria-label={formatDay(activeDay.date)}
                  className="flex flex-col gap-2"
                >
                  <h2 className="text-sm font-medium">
                    <time dateTime={activeDay.date}>
                      {formatDay(activeDay.date)}
                    </time>
                  </h2>
                  <Button
                    variant="outline"
                    size="sm"
                    className="w-fit"
                    onClick={() => onNewSchedule(activeDay.date)}
                  >
                    {uiText("plannerNewOnDay")}
                  </Button>
                  {activeDay.entries.length ? (
                    <ul className="divide-y">
                      {activeDay.entries.map((entry) => (
                        <li
                          key={`${entry.schedule.id}:${entry.occurrenceAt}`}
                          className="flex flex-wrap items-center gap-2 py-3"
                          data-planner-schedule={entry.schedule.id}
                        >
                          <time
                            dateTime={entry.occurrenceAt}
                            className="text-xs text-muted-foreground"
                          >
                            {clock(entry.occurrenceAt)}
                          </time>
                          <PlannerPeople
                            contacts={entry.schedule.participants ?? []}
                          />
                          <span className="min-w-0 flex-1 text-sm font-medium">
                            {entry.schedule.title}
                          </span>
                          <Badge variant="outline">
                            {uiText(
                              entry.schedule.status === "done"
                                ? "plannerStatusDone"
                                : entry.schedule.status === "cancelled"
                                  ? "plannerStatusCancelled"
                                  : "plannerStatusUpcoming",
                            )}
                          </Badge>
                          <Button
                            variant="outline"
                            size="sm"
                            onClick={() => onOpenSchedule(entry)}
                          >
                            {uiText("plannerOpenDetail")}
                          </Button>
                        </li>
                      ))}
                    </ul>
                  ) : (
                    <p className="text-sm text-muted-foreground">
                      {uiText("plannerNoSchedules")}
                    </p>
                  )}
                </section>
              ) : null}
            </>
          )}
        </>
      ) : null}
    </div>
  );
}
