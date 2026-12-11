import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { appIconSvg } from "../../packages/display/src/brand.ts";

const read = (path: string) =>
  readFileSync(
    fileURLToPath(new URL(`../../${path}`, import.meta.url)),
    "utf8",
  );

test("两种颜色都保留参考图的 21 个等大实心圆点", () => {
  for (const [variant, color] of [
    ["production", "#FFFFFF"],
    ["development", "#EF4444"],
  ] as const) {
    const svg = appIconSvg(variant);
    const circles = [
      ...svg.matchAll(/<circle cx="(\d+)" cy="(\d+)" r="(\d+)"/g),
    ];
    expect(circles.length).toBe(21);
    expect(
      [24, 44, 64, 84, 104].map(
        (y) => circles.filter((circle) => Number(circle[2]) === y).length,
      ),
    ).toEqual([3, 5, 5, 5, 3]);
    expect(circles.every((circle) => circle[3] === "7")).toBe(true);
    expect(svg).toContain(`fill="${color}"`);
    expect(svg).not.toMatch(/<rect|opacity|gradient|filter/i);
  }
});

test("桌面与手机配置分别选中正式白色及开发红色资源", () => {
  const release = JSON.parse(read("apps/desktop/src-tauri/tauri.conf.json"));
  const development = JSON.parse(
    read("apps/desktop/src-tauri/tauri.dev.conf.json"),
  );
  expect(
    release.bundle.icon.every((path: string) => !path.includes("development/")),
  ).toBe(true);
  expect(
    development.bundle.icon.every((path: string) =>
      path.includes("development/"),
    ),
  ).toBe(true);
  expect(JSON.parse(read("apps/desktop/package.json")).scripts.dev).toContain(
    "tauri.dev.conf.json",
  );
  const phone = Bun.YAML.parse(read("apps/ios/project.yml")) as {
    targets: {
      Assemble: {
        settings: {
          configs: Record<
            string,
            { ASSETCATALOG_COMPILER_APPICON_NAME: string }
          >;
        };
      };
    };
  };
  expect(
    phone.targets.Assemble.settings.configs.Debug
      .ASSETCATALOG_COMPILER_APPICON_NAME,
  ).toBe("AppIconDev");
  expect(
    phone.targets.Assemble.settings.configs.Release
      .ASSETCATALOG_COMPILER_APPICON_NAME,
  ).toBe("AppIcon");
  expect(read("apps/desktop/src-tauri/icons/icon.svg")).toBe(
    appIconSvg("production"),
  );
  expect(read("apps/desktop/src-tauri/icons/development/icon.svg")).toBe(
    appIconSvg("development"),
  );
});
