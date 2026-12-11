// 合成账户和记录验证共同详情、联系人独立写入及分页；不读取真实日程。
import { afterEach, beforeEach, expect, setSystemTime, test } from "bun:test";
import { setLanguage } from "@assemble/display";
import { act, useState } from "react";
import { BridgeError } from "@/lib/bridge";
import { plannerCalendar } from "@/lib/planner-calendar";
import type {
  PlannerAgendaEntry,
  PlannerAgendaPage,
  PlannerAgendaQuery,
  PlannerContact,
  ScheduleParticipants,
  ScheduleView,
  Snapshot,
} from "@/lib/types";
import { loadPlannerYear } from "@/PlannerAgendaBrowser";
import { PlannerCard } from "@/PlannerCard";
import { PlannerParticipants } from "@/PlannerParticipants";
import {
  button,
  cleanup,
  click,
  dialog,
  errorToastText,
  field,
  fill,
  render,
  settle,
  text,
} from "@/test-support/dom";
import { ACCOUNT, DEVICE, FakeBridge, snapshot } from "@/test-support/fakes";

const TING = { id: "contact-ting-synthetic", name: "Ting" };
const at = (day: number, hour: number) =>
  new Date(2026, 11, day, hour).toISOString();
const MUSICAL: ScheduleView = {
  id: "schedule-musical-synthetic",
  version: 7,
  createdBy: DEVICE.name,
  title: "观看《悲惨世界》",
  startAt: at(11, 19),
  endAt: at(11, 22),
  location: null,
  repeat: "none",
  repeatUntil: null,
  remindBefore: null,
  notes: null,
  occurrences: [at(11, 19)],
  participants: [TING],
};
function occurrence(item = MUSICAL): PlannerAgendaEntry {
  return {
    kind: "schedule",
    occurrenceAt: item.startAt,
    ...(item.endAt ? { occurrenceEndAt: item.endAt } : {}),
    schedule: {
      id: item.id,
      version: item.version,
      title: item.title,
      repeat: item.repeat,
      status: "upcoming",
      participants: item.participants,
    },
  };
}
function signedIn() {
  return snapshot({
    phase: "signedIn",
    planner: {
      revision: "7",
      schedules: [MUSICAL],
      reminders: [],
      notifications: [],
      compose: null,
      focus: null,
    },
    plannerSync: {
      lastAppliedAt: at(10, 12),
      refreshing: false,
      lastError: null,
    },
  });
}
class AgendaBridge extends FakeBridge {
  item = structuredClone(MUSICAL);
  people: PlannerContact[] = [
    TING,
    { id: "contact-sam-synthetic", name: "Sam" },
  ];
  queries: PlannerAgendaQuery[] = [];
  details: string[] = [];
  assignments: { id: string; version: number; ids: string[] }[] = [];
  createdNames: string[] = [];
  async plannerAgenda(query: PlannerAgendaQuery): Promise<PlannerAgendaPage> {
    this.queries.push(query);
    return {
      revision: "7",
      entries: query.cursor ? [] : [occurrence(this.item)],
      ...(query.cursor ? {} : { nextCursor: "last-page" }),
    };
  }
  async plannerContacts() {
    return this.people;
  }
  async scheduleGet(id: string) {
    this.details.push(id);
    return structuredClone(this.item);
  }
  async scheduleParticipants(_id: string): Promise<ScheduleParticipants> {
    return {
      version: this.item.version,
      contacts: this.item.participants ?? [],
    };
  }
  async setScheduleParticipants(id: string, version: number, ids: string[]) {
    this.assignments.push({ id, version, ids });
    this.item = {
      ...this.item,
      version: version + 1,
      participants: this.people.filter((person) => ids.includes(person.id)),
    };
    return {
      version: this.item.version,
      contacts: this.item.participants ?? [],
    };
  }
  async plannerContactCreate(name: string) {
    this.createdNames.push(name);
    const person = { id: "contact-new-synthetic", name };
    this.people = [...this.people, person];
    return person;
  }
}
beforeEach(async () => {
  document.body.replaceChildren();
  setSystemTime(new Date(2026, 11, 10, 12));
  await act(async () => setLanguage("zh-CN"));
});
afterEach(async () => {
  await cleanup();
  setSystemTime();
});
function detail() {
  const found = document.body.querySelector<HTMLElement>(
    "[data-schedule-detail]",
  );
  if (!found) throw new Error("Missing schedule detail");
  return found;
}
function expectPersonFirst(element: HTMLElement) {
  const content = text(element);
  expect(content.indexOf("Ting")).toBeLessThan(content.indexOf(MUSICAL.title));
  expect(content).not.toContain("和 Ting");
  expect(content).not.toContain("与 Ting");
}

function AccountHarness({ source }: { source: AgendaBridge }) {
  const [current, setCurrent] = useState<Snapshot>(source.current);
  return (
    <>
      <button
        type="button"
        onClick={() =>
          setCurrent({
            ...signedIn(),
            session: {
              phase: "signedIn",
              account: { ...ACCOUNT, id: "other-account-synthetic" },
              device: DEVICE,
            },
            planner: {
              revision: "0",
              schedules: [],
              reminders: [],
              notifications: [],
              compose: null,
              focus: null,
            },
          })
        }
      >
        切换测试账户
      </button>
      <PlannerCard
        source={source}
        snapshot={current}
        onError={() => {}}
        onQueryChange={() => {}}
      />
    </>
  );
}

function ModeHarness({ source }: { source: AgendaBridge }) {
  const [mode, setMode] = useState<"schedule" | "contacts">("schedule");
  return (
    <>
      <button type="button" onClick={() => setMode("contacts")}>
        打开通讯录
      </button>
      <button type="button" onClick={() => setMode("schedule")}>
        返回日程
      </button>
      <PlannerCard
        source={source}
        snapshot={source.current}
        mode={mode}
        onError={() => {}}
        onQueryChange={() => {}}
      />
    </>
  );
}

test("全年和独立通讯录打开同一日程详情，并保留返回后的选中日期", async () => {
  const source = new AgendaBridge(signedIn());
  const { host } = await render(<ModeHarness source={source} />);
  await settle();
  expect(button(host, "联系人")).toBeUndefined();
  expect(button(host, "Ting")).toBeUndefined();
  await click(button(host, "全年"));
  await settle();
  expect(source.queries.slice(-2).map((query) => query.cursor)).toEqual([
    undefined,
    "last-page",
  ]);
  const day = host.querySelector<HTMLElement>(
    '[data-planner-date="2026-12-11"]',
  );
  await click(day ?? undefined);
  expectPersonFirst(
    host.querySelector("[data-planner-schedule]") as HTMLElement,
  );
  await click(button(host, "查看详情"));
  await settle();
  expect(detail().dataset.scheduleDetail).toBe(MUSICAL.id);
  expectPersonFirst(detail());
  await click(button(detail(), "关闭"));
  await click(button(host, "打开通讯录"));
  await settle();
  expect(button(host, "日历")).toBeUndefined();
  expect(button(host, "全年")).toBeUndefined();
  await click(button(host, "Ting"));
  await settle();
  expect(source.queries.at(-1)?.contactId).toBe(TING.id);
  expectPersonFirst(
    host.querySelector(
      '[data-slot="card-content"]:not([hidden]) [data-planner-schedule]',
    ) as HTMLElement,
  );
  await click(button(host, "查看详情"));
  await settle();
  expect(detail().dataset.scheduleDetail).toBe(MUSICAL.id);
  expect(source.details).toEqual([MUSICAL.id, MUSICAL.id]);
  expectPersonFirst(detail());
  await click(button(detail(), "关闭"));
  await click(button(host, "返回日程"));
  await settle();
  expect(day?.getAttribute("aria-pressed")).toBe("true");
  expect(source.queries.at(-1)?.contactId).toBeUndefined();
});

test("按日选择重复日程时显示这场的时间，编辑仍保留系列起点", async () => {
  const source = new AgendaBridge(signedIn());
  source.item = {
    ...MUSICAL,
    startAt: at(4, 19),
    endAt: at(4, 22),
    repeat: "weekly",
    repeatUntil: at(31, 23),
  };
  source.plannerAgenda = async () => ({
    revision: "7",
    entries: [occurrence({ ...MUSICAL, repeat: "weekly" })],
  });
  const { host } = await render(
    <PlannerCard
      source={source}
      snapshot={source.current}
      onError={() => {}}
      onQueryChange={() => {}}
    />,
  );
  await settle();
  await click(button(host, "2026年12月11日 · 有日程"));
  await click(button(host, "查看详情"));
  await settle();
  expect(
    [...detail().querySelectorAll("time")].map((time) => time.dateTime),
  ).toEqual([MUSICAL.startAt, at(11, 22)]);
  await click(button(detail(), "修改日程"));
  expect(
    (field(dialog("修改日程"), "开始时间") as HTMLInputElement).value,
  ).toBe("2026-12-04 19:00");
  await fill(dialog("修改日程"), "标题", "重复日程改名");
  await click(button(dialog("修改日程"), "保存"));
  expect(source.lastSubmitted).toMatchObject({
    title: "重复日程改名",
    startAt: at(4, 19),
    endAt: at(4, 22),
    repeat: "weekly",
    repeatUntil: at(31, 23),
  });
});

test("默认左侧月历和右侧当天日程，跨年翻月更新查询并在选中日期新建", async () => {
  const source = new AgendaBridge(signedIn());
  source.plannerAgenda = async (query) => {
    source.queries.push(query);
    const nextYear = new Date(query.from).getFullYear() === 2027;
    return { revision: "7", entries: nextYear ? [] : [occurrence()] };
  };
  const { host } = await render(
    <PlannerCard
      source={source}
      snapshot={source.current}
      onError={() => {}}
      onQueryChange={() => {}}
    />,
  );
  await settle();
  expect(button(host, "日历")?.getAttribute("role")).toBe("radio");
  expect(button(host, "日历")?.getAttribute("aria-checked")).toBe("true");
  expect(source.queries[0]?.from).toBe(new Date(2026, 11, 1).toISOString());
  expect(source.queries[0]?.until).toBe(new Date(2027, 0, 1).toISOString());
  const panels = host.querySelectorAll<HTMLElement>(
    "[data-planner-month-view] > section",
  );
  expect(panels[0]?.getAttribute("aria-label")).toBe("日历");
  expect(panels[1]?.getAttribute("aria-label")).toBe("2026年12月10日");
  expect(text(panels[1])).not.toContain(MUSICAL.title);
  await click(button(host, "2026年12月11日 · 有日程"));
  expect(panels[1]?.getAttribute("aria-label")).toBe("2026年12月11日");
  expectPersonFirst(
    panels[1].querySelector("[data-planner-schedule]") as HTMLElement,
  );
  await click(button(host, "查看详情"));
  await settle();
  expect(source.details).toEqual([MUSICAL.id]);
  await click(button(detail(), "关闭"));
  await click(button(host, "下一月"));
  await settle();
  expect(source.queries.at(-1)?.from).toBe(new Date(2027, 0, 1).toISOString());
  expect(source.queries.at(-1)?.until).toBe(new Date(2027, 1, 1).toISOString());
  await click(button(host, "2027年1月2日 · 无日程"));
  await click(button(host, "在这天新建日程"));
  const create = dialog("新建日程");
  expect((field(create, "开始时间") as HTMLInputElement).value).toBe(
    "2027-01-02 09:00",
  );
  await fill(create, "标题", "合成测试安排");
  await click(button(create, "保存"));
  expect(source.lastSubmitted).toMatchObject({
    title: "合成测试安排",
    startAt: new Date(2027, 0, 2, 9).toISOString(),
  });
  expect(text(host)).toContain("2027年1月2日");
});

test("一起的人支持 @ 搜索、多选与新增，仅独立保存联系人 ID 和看见的版本", async () => {
  const source = new AgendaBridge(signedIn());
  const { host } = await render(
    <PlannerParticipants
      source={source}
      scheduleId={MUSICAL.id}
      onChanged={() => {}}
    />,
  );
  await settle();
  await fill(host, "搜索或添加联系人", "@Sam");
  await click(
    host.querySelector<HTMLElement>('[role="checkbox"][aria-label="Sam"]') ??
      undefined,
  );
  await fill(host, "搜索或添加联系人", "@Alex");
  await click(button(host, "添加联系人 Alex"));
  expect(source.createdNames).toEqual(["Alex"]);
  await click(button(host, "保存一起的人"));
  expect(source.assignments).toEqual([
    {
      id: MUSICAL.id,
      version: 7,
      ids: [TING.id, "contact-sam-synthetic", "contact-new-synthetic"],
    },
  ]);
  expect(source.item.title).toBe(MUSICAL.title);
  expect(source.item.startAt).toBe(MUSICAL.startAt);
  expect(source.item.endAt).toBe(MUSICAL.endAt);
  expect(text(host)).toContain("一起的人已保存");
});

test("联系人保存冲突后显示重新选择提示并采用最新版本，不覆盖另一端", async () => {
  const source = new AgendaBridge(signedIn());
  const { host } = await render(
    <PlannerParticipants
      source={source}
      scheduleId={MUSICAL.id}
      onChanged={() => {}}
    />,
  );
  await settle();
  await click(
    host.querySelector<HTMLElement>('[role="checkbox"][aria-label="Sam"]') ??
      undefined,
  );
  const save = source.setScheduleParticipants.bind(source);
  let first = true;
  source.setScheduleParticipants = async (id, version, ids) => {
    if (first) {
      first = false;
      source.item = {
        ...source.item,
        version: 8,
        participants: [source.people[1]],
      };
      throw new BridgeError("VERSION_CONFLICT", "Fixture conflict");
    }
    return save(id, version, ids);
  };
  await click(button(host, "保存一起的人"));
  await settle();
  expect(errorToastText()).toContain(
    "日程已在别处更新，请重新选择一起的人后保存",
  );
  expect(
    host
      .querySelector('[role="checkbox"][aria-label="Ting"]')
      ?.getAttribute("aria-checked"),
  ).toBe("false");
  expect(
    host
      .querySelector('[role="checkbox"][aria-label="Sam"]')
      ?.getAttribute("aria-checked"),
  ).toBe("true");
  await click(
    host.querySelector<HTMLElement>('[role="checkbox"][aria-label="Ting"]') ??
      undefined,
  );
  await click(button(host, "保存一起的人"));
  expect(source.assignments).toEqual([
    { id: MUSICAL.id, version: 8, ids: ["contact-sam-synthetic", TING.id] },
  ]);
});

test("全年读取失败提供重试，成功空名单才展示没有日程", async () => {
  const source = new AgendaBridge(signedIn());
  source.plannerAgenda = async () => {
    throw new BridgeError("UNREACHABLE", "Fixture unavailable");
  };
  const { host } = await render(
    <PlannerCard
      source={source}
      snapshot={source.current}
      onError={() => {}}
      onQueryChange={() => {}}
    />,
  );
  await click(button(host, "全年"));
  await settle();
  expect(errorToastText()).toContain("日程暂时无法读取，请重试");
  expect(text(host)).not.toContain("没有日程");
  source.plannerAgenda = async () => ({ revision: "7", entries: [] });
  await click(button(host, "重试"));
  await settle();
  expect(text(host)).toContain("没有日程");
  expect(errorToastText()).not.toContain("日程暂时无法读取");
});

test("月历读取失败仍可选日期，重试后在右侧显示所选日期的记录", async () => {
  const source = new AgendaBridge(signedIn());
  source.plannerAgenda = async () => {
    throw new BridgeError("UNREACHABLE", "Fixture unavailable");
  };
  const { host } = await render(
    <PlannerCard
      source={source}
      snapshot={source.current}
      onError={() => {}}
      onQueryChange={() => {}}
    />,
  );
  await settle();
  await click(button(host, "2026年12月11日"));
  expect(errorToastText()).toContain("日程暂时无法读取，请重试");
  expect(text(host)).not.toContain("没有日程");
  source.plannerAgenda = async () => ({
    revision: "7",
    entries: [occurrence()],
  });
  await click(button(host, "重试"));
  await settle();
  expect(
    host
      .querySelector("[data-planner-month-view] > section:last-child time")
      ?.getAttribute("datetime"),
  ).toBe("2026-12-11");
  expect(button(host, "查看详情")).toBeDefined();
});

test("保存联系人后共同详情重读日程版本，再交给正文编辑表单", async () => {
  const source = new AgendaBridge(signedIn());
  const { host } = await render(
    <PlannerCard
      source={source}
      snapshot={source.current}
      onError={() => {}}
      onQueryChange={() => {}}
    />,
  );
  await settle();
  await click(button(host, "2026年12月11日 · 有日程"));
  await click(button(host, "查看详情"));
  await settle();
  await click(
    detail().querySelector<HTMLElement>(
      '[role="checkbox"][aria-label="Sam"]',
    ) ?? undefined,
  );
  await click(button(detail(), "保存一起的人"));
  await settle();
  expect(source.details).toEqual([MUSICAL.id, MUSICAL.id]);
  await click(button(detail(), "修改日程"));
  expect(field(dialog("修改日程"), "标题").value).toBe(MUSICAL.title);
  await click(button(dialog("修改日程"), "保存"));
  expect(source.calls).toContain(
    `scheduleUpdate:${MUSICAL.id}:8:${MUSICAL.title}`,
  );
});

test("切换账户会卸载旧详情，迟到的读取不进入新账户界面", async () => {
  const source = new AgendaBridge(signedIn());
  let resolve!: (item: ScheduleView) => void;
  source.scheduleGet = (id) => {
    source.details.push(id);
    return new Promise((done) => {
      resolve = done;
    });
  };
  const { host } = await render(<AccountHarness source={source} />);
  await settle();
  await click(button(host, "2026年12月11日 · 有日程"));
  await click(button(host, "查看详情"));
  source.plannerAgenda = async () => ({ revision: "0", entries: [] });
  await click(button(host, "切换测试账户"));
  await act(async () => resolve(MUSICAL));
  expect(document.body.querySelector("[data-schedule-detail]")).toBeNull();
  expect(text(host)).not.toContain(MUSICAL.title);
});

test("全年分页修订过期时整批重拉，不能混入旧页", async () => {
  const source = new AgendaBridge(signedIn());
  let calls = 0;
  source.plannerAgenda = async (query) => {
    calls++;
    if (calls === 1)
      return {
        revision: "6",
        entries: [occurrence({ ...MUSICAL, id: "stale-synthetic" })],
        nextCursor: "old",
      };
    if (query.cursor === "old")
      throw new BridgeError("QUERY_STALE", "Fixture stale cursor");
    return { revision: "7", entries: [occurrence()] };
  };
  const result = await loadPlannerYear(source, 2026);
  expect(calls).toBe(3);
  expect(result.map((entry) => entry.schedule.id)).toEqual([MUSICAL.id]);
});

test("全年日期包含闰日，跨日安排在午夜结束时不点亮下一天", () => {
  const start = new Date(2024, 1, 28, 23).toISOString();
  const end = new Date(2024, 2, 1, 0).toISOString();
  const { weeks } = plannerCalendar(2024, [
    { ...occurrence(), occurrenceAt: start, occurrenceEndAt: end },
  ]);
  const days = weeks.flat().filter((day) => day !== null);
  expect(days).toHaveLength(366);
  expect(
    days.filter((day) => day.entries.length).map((day) => day.date),
  ).toEqual(["2024-02-28", "2024-02-29"]);
});
