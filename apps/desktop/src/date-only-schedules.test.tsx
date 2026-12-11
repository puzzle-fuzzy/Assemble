import { afterEach, expect, test } from "bun:test";
import { plannerCalendar } from "./lib/planner-calendar";
import {
  clock,
  isDateOnly,
  problemWith,
  toLocalInput,
} from "./lib/planner-text";
import type { PlannerAgendaEntry } from "./lib/types";
import { type Draft, PlannerForm } from "./PlannerForm";
import { button, cleanup, click, fill, render } from "./test-support/dom";

afterEach(cleanup);

test("只填日期时不提交占位时刻、结束时间或提醒", async () => {
  let saved: Draft | undefined;
  const { host } = await render(
    <PlannerForm
      form={{ kind: "schedule", original: null }}
      pending={false}
      onSave={async (value) => {
        saved = value;
      }}
      onClose={() => {}}
      onRemove={null}
    />,
  );
  await fill(host, "标题", "出游");
  await fill(host, "开始时间", "2026-10-02 19:30");
  await fill(host, "结束时间", "2026-10-02 21:00");
  await click(
    host.querySelector<HTMLElement>('[role="checkbox"]') ?? undefined,
  );
  await click(button(host, "保存"));
  expect(saved).toMatchObject({
    start: "2026-10-02",
    end: null,
    remindBefore: null,
  });
  expect(toLocalInput(saved?.start ?? "")).toBe("2026-10-02");
  expect(clock("2026-10-02")).toBe("");
  expect(isDateOnly("2026-02-30")).toBe(false);
  expect(
    problemWith({ title: "出游", at: "2026-02-30", end: "", dateOnly: true }),
  ).not.toBeNull();
});

test("日期索引在查看设备时区改变后仍只属于原日期", () => {
  const entry: PlannerAgendaEntry = {
    kind: "schedule",
    occurrenceAt: "2026-10-01T16:00:00.000Z",
    occurrenceEndAt: "2026-10-02T16:00:00.000Z",
    schedule: {
      id: "date",
      version: 1,
      status: "done",
      title: "出游",
      repeat: "none",
      dateOnly: true,
    },
  };
  const days = plannerCalendar(2026, [entry])
    .weeks.flat()
    .filter((day) => day?.entries.length);
  expect(days.map((day) => day?.date)).toEqual(["2026-10-02"]);
});

test.each([false, true])(
  "清空既有日程的具体时间后，不保留旧时刻及提醒（compact=%s）",
  async (compact) => {
    let saved: Draft | undefined;
    const startAt = new Date(2026, 9, 2, 19, 30, 45).toISOString();
    const { host } = await render(
      <PlannerForm
        compact={compact}
        form={{
          kind: "schedule",
          original: {
            id: "existing",
            version: 2,
            status: "upcoming",
            createdBy: "fixture",
            title: "待确定时刻的出行",
            startAt,
            endAt: new Date(2026, 9, 2, 21).toISOString(),
            repeat: "none",
            repeatUntil: null,
            remindBefore: 30,
            location: null,
            notes: null,
            occurrences: [startAt],
          },
        }}
        pending={false}
        onSave={async (value) => {
          saved = value;
        }}
        onClose={() => {}}
        onRemove={null}
      />,
    );
    await click(
      host.querySelector<HTMLElement>('[role="checkbox"]') ?? undefined,
    );
    await click(button(host, "保存"));
    expect(saved).toMatchObject({
      start: "2026-10-02",
      end: null,
      remindBefore: null,
    });
  },
);

test("切换时间选项后恢复原有时刻，不悄悄改成默认时刻", async () => {
  let saved: Draft | undefined;
  const { host } = await render(
    <PlannerForm
      form={{ kind: "schedule", original: null }}
      pending={false}
      onSave={async (value) => {
        saved = value;
      }}
      onClose={() => {}}
      onRemove={null}
    />,
  );
  await fill(host, "标题", "晚间安排");
  await fill(host, "开始时间", "2026-10-02 21:13");
  const checkbox =
    host.querySelector<HTMLElement>('[role="checkbox"]') ?? undefined;
  await click(checkbox);
  await click(checkbox);
  await click(button(host, "保存"));
  expect(saved?.start).toBe(new Date(2026, 9, 2, 21, 13).toISOString());
});
