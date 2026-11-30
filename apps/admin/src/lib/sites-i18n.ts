import { registerTranslations, useTranslation } from "@assemble/display";
import en from "../locales/sites.en.json";
import zhCN from "../locales/sites.zh-CN.json";

registerTranslations("adminSites", { "zh-CN": zhCN, en });

export function useSitesTranslation() {
  return useTranslation("adminSites");
}
