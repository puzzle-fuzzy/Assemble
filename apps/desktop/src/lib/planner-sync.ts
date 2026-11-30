// 只格式化 Rust 回执的时间；连接状态和本机按钮点击都不能产生成功时间。
import { i18n, registerTranslations } from "@assemble/display";
import en from "@/locales/planner-sync.en.json";
import zhCN from "@/locales/planner-sync.zh-CN.json";
import { textLocale } from "./text-i18n";
import type { PlannerSync } from "./types";

registerTranslations("plannerSync", { "zh-CN": zhCN, en });

export function plannerSyncText(
  key: keyof typeof en,
  options: Record<string, unknown> = {},
): string {
  return i18n.t(key, { ...options, ns: "plannerSync" });
}

export function plannerSyncStatus(
  sync: PlannerSync,
  refreshing: boolean,
): string {
  if (refreshing) return plannerSyncText("refreshing");
  const at = sync.lastAppliedAt
    ? new Intl.DateTimeFormat(textLocale(), {
        dateStyle: "short",
        timeStyle: "medium",
        hour12: false,
      }).format(new Date(sync.lastAppliedAt))
    : null;
  if (sync.lastError) {
    return at
      ? plannerSyncText("failedRetained", { at })
      : plannerSyncText("failed");
  }
  return at ? plannerSyncText("updated", { at }) : plannerSyncText("never");
}
