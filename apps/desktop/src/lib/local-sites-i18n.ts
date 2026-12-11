import { i18n, registerTranslations, useTranslation } from "@assemble/display";
import en from "@/locales/local-sites.en.json";
import zhCN from "@/locales/local-sites.zh-CN.json";

registerTranslations("localSites", { "zh-CN": zhCN, en });
export const useLocalSitesTranslation = () => useTranslation("localSites");
export function localSitesText(
  key: string,
  options: Record<string, unknown> = {},
) {
  return i18n.t(key, { ...options, ns: "localSites" });
}

export function localSitesError(error: unknown) {
  const code =
    typeof error === "object" && error !== null && "code" in error
      ? String(error.code)
      : "";
  return localSitesText(
    `errors.${Object.hasOwn(en.errors, code) ? code : "LOCAL_SITES_FAILED"}`,
  );
}
