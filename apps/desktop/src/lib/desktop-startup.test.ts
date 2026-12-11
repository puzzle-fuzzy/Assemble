import { expect, test } from "bun:test";
import { desktopStartup } from "./desktop-startup";

test("原生调用卡住时结束等待，用户取消与超时区分，迟到结果不改变已经结束的等待", async () => {
  const pending = Promise.withResolvers<string>();
  await expect(
    desktopStartup(pending.promise, new AbortController().signal, 5),
  ).rejects.toMatchObject({ code: "DESKTOP_STATE_TIMEOUT" });
  const controller = new AbortController();
  const cancelled = desktopStartup(pending.promise, controller.signal, 1_000);
  controller.abort();
  await expect(cancelled).rejects.toMatchObject({
    code: "DESKTOP_STATE_CANCELLED",
  });
  pending.resolve("late private state");
  await expect(
    desktopStartup(Promise.resolve("ready"), new AbortController().signal, 100),
  ).resolves.toBe("ready");
});
