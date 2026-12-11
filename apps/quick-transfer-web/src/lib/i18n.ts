import { registerTranslations, useTranslation } from "@assemble/display";
import en from "../locales/en.json";
import zhCN from "../locales/zh-CN.json";

registerTranslations("quickTransfer", { "zh-CN": zhCN, en });
export const useQuickTranslation = () => useTranslation("quickTransfer");
