// 只将 Rust 已展开的发生时间摆到本地日期里，不在界面重新推演重复规则。
import { occurrenceDate } from "@/lib/planner-text";
import type { PlannerAgendaEntry } from "@/lib/types";

export function localCalendarDate(date: Date): string {
  return `${String(date.getFullYear()).padStart(4, "0")}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`;
}

function calendarDate(year: number, month: number, day: number) {
  const date = new Date(0);
  date.setFullYear(year, month, day);
  date.setHours(0, 0, 0, 0);
  return date;
}

export function plannerYearRange(year: number) {
  return {
    from: calendarDate(year, 0, 1).toISOString(),
    until: calendarDate(year + 1, 0, 1).toISOString(),
  };
}

export function plannerMonthRange(year: number, month: number) {
  return {
    from: calendarDate(year, month, 1).toISOString(),
    until: calendarDate(year, month + 1, 1).toISOString(),
  };
}

export interface PlannerCalendarDay {
  date: string;
  month: number;
  entries: PlannerAgendaEntry[];
}

export function plannerCalendar(year: number, entries: PlannerAgendaEntry[]) {
  const start = calendarDate(year, 0, 1);
  const end = calendarDate(year + 1, 0, 1);
  const byDate = new Map<string, PlannerAgendaEntry[]>();
  for (const entry of entries) {
    const dateOnly = entry.schedule.dateOnly;
    const [dateYear, dateMonth, dateDay] = dateOnly
      ? occurrenceDate(entry.occurrenceAt).split("-").map(Number)
      : [0, 0, 0];
    const first = dateOnly
      ? calendarDate(dateYear, dateMonth - 1, dateDay)
      : new Date(entry.occurrenceAt);
    const last =
      entry.occurrenceEndAt && !dateOnly
        ? new Date(
            Math.max(
              first.getTime(),
              new Date(entry.occurrenceEndAt).getTime() - 1,
            ),
          )
        : first;
    const day = calendarDate(
      first.getFullYear(),
      first.getMonth(),
      first.getDate(),
    );
    if (day < start) day.setTime(start.getTime());
    while (day <= last && day < end) {
      const key = localCalendarDate(day);
      const list = byDate.get(key) ?? [];
      list.push(entry);
      byDate.set(key, list);
      // 按当地日历前进，跨夏令时的那天不一定有二十四小时。
      day.setDate(day.getDate() + 1);
    }
  }
  const days: (PlannerCalendarDay | null)[] = Array(start.getDay()).fill(null);
  for (
    const date = new Date(start);
    date < end;
    date.setDate(date.getDate() + 1)
  ) {
    const key = localCalendarDate(date);
    days.push({
      date: key,
      month: date.getMonth(),
      entries: byDate.get(key) ?? [],
    });
  }
  while (days.length % 7) days.push(null);
  const weeks: (PlannerCalendarDay | null)[][] = [];
  const months: { month: number; span: number }[] = [];
  for (let offset = 0; offset < days.length; offset += 7) {
    const week = days.slice(offset, offset + 7);
    weeks.push(week);
    const month = week.find((day) => day !== null)?.month;
    if (month === undefined) continue;
    const previous = months.at(-1);
    if (previous?.month === month) previous.span++;
    else months.push({ month, span: 1 });
  }
  return { weeks, months };
}
