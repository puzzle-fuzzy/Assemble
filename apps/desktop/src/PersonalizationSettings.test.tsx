import { afterEach, expect, test } from "bun:test";
import {
  getDisplayPreferences,
  resetPersonalization,
  setLanguage,
  setTheme,
} from "@assemble/display";
import { DisplayPreferencesItems } from "@assemble/ui/display-preferences";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuTrigger,
} from "@assemble/ui/dropdown-menu";
import { act } from "react";
import { PersonalizationSettings } from "@/PersonalizationSettings";
import {
  button,
  cleanup,
  click,
  render,
  settle,
  text,
} from "@/test-support/dom";

afterEach(async () => {
  await cleanup();
  resetPersonalization();
  setLanguage("zh-CN");
  setTheme("system");
});

test("颜色菜单和圆角支持键盘即时调整，语言切换保留偏好并可恢复默认", async () => {
  const view = await render(<PersonalizationSettings />);
  const select = view.host.querySelector<HTMLElement>(
    '[role="combobox"][id$="-color"]',
  );
  if (!select) throw new Error("theme selector missing");
  await act(async () => {
    select.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
    );
  });
  await settle();
  const amber = [
    ...document.body.querySelectorAll<HTMLElement>('[role="option"]'),
  ].find((item) => item.textContent === "琥珀");
  await click(amber);
  expect(getDisplayPreferences().accentColor).toBe("amber");
  expect(document.documentElement.dataset.accentColor).toBe("amber");
  const slider = view.host.querySelector<HTMLElement>('[role="slider"]');
  if (!slider) throw new Error("radius slider missing");
  expect(slider.getAttribute("aria-labelledby")).toBeTruthy();
  await act(async () => {
    slider.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Home", bubbles: true }),
    );
  });
  expect(getDisplayPreferences().radius).toBe(0);
  expect(document.documentElement.style.getPropertyValue("--radius")).toBe(
    "0rem",
  );
  await act(async () => setLanguage("en"));
  expect(text(view.host)).toContain("Personalization");
  expect(text(view.host)).toContain("Amber");
  expect(slider.getAttribute("aria-valuenow")).toBe("0");
  await click(button(view.host, "Reset appearance"));
  expect(getDisplayPreferences()).toMatchObject({
    accentColor: "blue",
    radius: 10,
    language: "en",
  });
  expect(button(view.host, "Reset appearance")?.disabled).toBe(true);
});

async function choose(select: HTMLElement | null, name: string) {
  if (!select) throw new Error("display selector missing");
  await act(async () => {
    select.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
    );
  });
  await settle();
  const option = [
    ...document.body.querySelectorAll<HTMLElement>('[role="option"]'),
  ].find((item) => item.textContent === name);
  await click(option);
}

test("个性化与账户菜单双向同步语言和深浅模式，跟随系统仍可选", async () => {
  const view = await render(
    <>
      <PersonalizationSettings />
      <DropdownMenu>
        <DropdownMenuTrigger>偏好菜单</DropdownMenuTrigger>
        <DropdownMenuContent>
          <DisplayPreferencesItems flat />
        </DropdownMenuContent>
      </DropdownMenu>
    </>,
  );
  const language = view.host.querySelector<HTMLElement>(
    '[id$="-language"][role="combobox"]',
  );
  const appearance = view.host.querySelector<HTMLElement>(
    '[id$="-appearance"][role="combobox"]',
  );
  await choose(language, "English");
  expect(getDisplayPreferences().language).toBe("en");
  expect(document.documentElement.lang).toBe("en");
  expect(text(view.host)).toContain("Language");
  await choose(appearance, "Dark");
  expect(getDisplayPreferences().theme).toBe("dark");
  expect(document.documentElement.classList.contains("dark")).toBe(true);
  const menu = button(view.host, "偏好菜单");
  if (!menu) throw new Error("display menu missing");
  await act(async () => {
    menu.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
    );
  });
  await settle();
  const items = () => [
    ...document.body.querySelectorAll<HTMLElement>('[role="menuitemradio"]'),
  ];
  expect(
    items()
      .find((item) => item.textContent === "English")
      ?.getAttribute("aria-checked"),
  ).toBe("true");
  expect(
    items()
      .find((item) => item.textContent === "Dark")
      ?.getAttribute("aria-checked"),
  ).toBe("true");
  await click(items().find((item) => item.textContent === "简体中文"));
  expect(language?.textContent).toBe("简体中文");
  await click(items().find((item) => item.textContent === "浅色"));
  expect(appearance?.textContent).toBe("浅色");
  await act(async () => {
    document.activeElement?.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
  });
  await settle();
  await choose(appearance, "跟随系统");
  expect(getDisplayPreferences().theme).toBe("system");
  expect(document.documentElement.style.colorScheme).toBe("light dark");
});
