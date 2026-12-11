// 只组合现有 shadcn 菜单；两端入口共享选项、选中状态与键盘操作。
import { useDisplayPreferences } from "@assemble/display";
import { LanguagesIcon, MonitorIcon, MoonIcon, SunIcon } from "lucide-react";
import { useUiTranslation } from "../lib/i18n";
import { Button } from "./button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from "./dropdown-menu";

export function DisplayPreferencesItems({ flat = false }: { flat?: boolean }) {
  const { t } = useUiTranslation();
  const { language, theme, setLanguage, setTheme } = useDisplayPreferences();
  const ThemeIcon =
    theme === "system" ? MonitorIcon : theme === "dark" ? MoonIcon : SunIcon;
  const keepMenuOpen = flat
    ? (event: Event) => event.preventDefault()
    : undefined;
  const languages = (
    <DropdownMenuRadioGroup
      aria-label={t("language")}
      value={language}
      onValueChange={(value) => {
        if (value === "zh-CN" || value === "en") setLanguage(value);
      }}
    >
      <DropdownMenuRadioItem value="zh-CN" onSelect={keepMenuOpen}>
        {flat ? <LanguagesIcon aria-hidden="true" /> : null}
        <span lang="zh-CN">简体中文</span>
      </DropdownMenuRadioItem>
      <DropdownMenuRadioItem value="en" onSelect={keepMenuOpen}>
        {flat ? <LanguagesIcon aria-hidden="true" /> : null}
        <span lang="en">English</span>
      </DropdownMenuRadioItem>
    </DropdownMenuRadioGroup>
  );
  const themes = (
    <DropdownMenuRadioGroup
      aria-label={t("appearance")}
      value={theme}
      onValueChange={(value) => {
        if (value === "light" || value === "dark" || value === "system")
          setTheme(value);
      }}
    >
      <DropdownMenuRadioItem value="light" onSelect={keepMenuOpen}>
        <SunIcon aria-hidden="true" />
        {t("light")}
      </DropdownMenuRadioItem>
      <DropdownMenuRadioItem value="dark" onSelect={keepMenuOpen}>
        <MoonIcon aria-hidden="true" />
        {t("dark")}
      </DropdownMenuRadioItem>
      <DropdownMenuRadioItem value="system" onSelect={keepMenuOpen}>
        <MonitorIcon aria-hidden="true" />
        {t("system")}
      </DropdownMenuRadioItem>
    </DropdownMenuRadioGroup>
  );
  if (flat) {
    return (
      <>
        {languages}
        <DropdownMenuSeparator />
        {themes}
      </>
    );
  }
  return (
    <DropdownMenuGroup>
      <DropdownMenuSub>
        <DropdownMenuSubTrigger>
          <LanguagesIcon aria-hidden="true" />
          {t("language")}
        </DropdownMenuSubTrigger>
        <DropdownMenuSubContent>{languages}</DropdownMenuSubContent>
      </DropdownMenuSub>
      <DropdownMenuSub>
        <DropdownMenuSubTrigger>
          <ThemeIcon aria-hidden="true" />
          {t("appearance")}
        </DropdownMenuSubTrigger>
        <DropdownMenuSubContent>{themes}</DropdownMenuSubContent>
      </DropdownMenuSub>
    </DropdownMenuGroup>
  );
}

export function DisplayPreferencesMenu() {
  const { t } = useUiTranslation();
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button variant="ghost" size="icon" aria-label={t("preferences")}>
          <LanguagesIcon />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="min-w-48">
        <DisplayPreferencesItems />
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
