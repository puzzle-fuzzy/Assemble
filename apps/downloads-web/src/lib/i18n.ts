import { registerTranslations, useTranslation } from "@assemble/display";
import en from "../locales/en.json";
import zh from "../locales/zh-CN.json";

registerTranslations("webDownloads", { "zh-CN": zh, en });
export const useDownloadsTranslation = () => useTranslation("webDownloads");

export const errorKey = (code: string): keyof typeof en =>
  Object.hasOwn(en, code) ? (code as keyof typeof en) : "networkError";
