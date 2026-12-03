import { i18n, registerTranslations } from "@assemble/display";
import en from "@/locales/shared-text.en.json";
import zhCN from "@/locales/shared-text.zh-CN.json";

registerTranslations("sharedText", { "zh-CN": zhCN, en });
export function sharedTextText(key: keyof typeof en): string {
  return i18n.t(key, { ns: "sharedText" });
}
