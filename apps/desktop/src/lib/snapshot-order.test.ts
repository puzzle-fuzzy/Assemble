import { expect, test } from "bun:test";
import { isSnapshotRevision, SnapshotOrder } from "./snapshot-order";

test("快照修订号严格使用 canonical 十进制 u64，不作数字转换或缺省回退", () => {
  for (const value of ["0", "1", "9007199254740993", "18446744073709551615"]) {
    expect(isSnapshotRevision(value), String(value)).toBe(true);
  }
  for (const value of [
    undefined,
    null,
    0,
    1,
    "",
    "00",
    "01",
    "+1",
    "-1",
    "1.0",
    "1e1",
    " 1",
    "1 ",
    "1\n",
    "1\r\n",
    "0\n",
    "18446744073709551616",
    "9".repeat(1000),
  ]) {
    expect(isSnapshotRevision(value), String(value)).toBe(false);
  }
});

test("超过 JS 安全整数边界的相邻修订仍正确排序，相等和更旧的快照被丢弃", () => {
  const order = new SnapshotOrder();
  const accept = (snapshotRevision: string) =>
    order.accept({ snapshotRevision });
  expect(accept("0")).toBe(true);
  expect(accept("0")).toBe(false);
  expect(accept("9007199254740992")).toBe(true);
  expect(accept("9007199254740993")).toBe(true);
  expect(accept("9007199254740992")).toBe(false);
  expect(accept("9007199254740993")).toBe(false);
  expect(accept("18446744073709551615")).toBe(true);
  expect(accept("18446744073709551616")).toBe(false);
});

test("无效修订不会污染水位，各个消费者互不抢占同一份快照", () => {
  const first = new SnapshotOrder();
  const second = new SnapshotOrder();
  expect(first.accept({ snapshotRevision: "01" })).toBe(false);
  expect(first.accept({ snapshotRevision: "0" })).toBe(true);
  expect(second.accept({ snapshotRevision: "0" })).toBe(true);
  expect(first.accept({ snapshotRevision: "1" })).toBe(true);
  expect(second.accept({ snapshotRevision: "1" })).toBe(true);
});
