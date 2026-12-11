import { expect, test } from "bun:test";
import { fileURLToPath } from "node:url";

function entries(value: unknown, prefix = ""): Map<string, string> {
  const result = new Map<string, string>();
  if (!value || typeof value !== "object" || Array.isArray(value))
    throw new Error("translation dictionary must be an object");
  for (const [key, child] of Object.entries(value)) {
    const path = prefix ? `${prefix}.${key}` : key;
    if (typeof child === "string") result.set(path, child);
    else
      for (const [nestedKey, text] of entries(child, path))
        result.set(nestedKey, text);
  }
  return result;
}

function baseKey(key: string) {
  return key.replace(/_(zero|one|two|few|many|other)$/, "");
}
function variables(text: string) {
  return [...text.matchAll(/\{\{\s*([^},\s]+)[^}]*\}\}/g)]
    .map((match) => match[1])
    .sort();
}

// 仓库里每一对中英字典都在这里：名字、目录、中文文件、英文文件。
// 浏览器插件商店用的 `_locales` 不在其中：那是给商店的说明，不是界面文案。
const DICTIONARIES = [
  ["匿名网页下载", "apps/downloads-web/src/locales/", "zh-CN.json", "en.json"],
  ["管理端", "apps/admin/src/locales/", "zh-CN.json", "en.json"],
  [
    "管理端·操作日志",
    "apps/admin/src/locales/",
    "activity.zh-CN.json",
    "activity.en.json",
  ],
  [
    "管理端·账户操作",
    "apps/admin/src/locales/",
    "operations.zh-CN.json",
    "operations.en.json",
  ],
  [
    "管理端·静态站点",
    "apps/admin/src/locales/",
    "sites.zh-CN.json",
    "sites.en.json",
  ],
  ["管理端·DHT", "apps/admin/src/locales/", "dht.zh-CN.json", "dht.en.json"],
  ["桌面界面", "apps/desktop/src/locales/", "zh-CN.json", "en.json"],
  [
    "桌面·局域网静态服务",
    "apps/desktop/src/locales/",
    "local-sites.zh-CN.json",
    "local-sites.en.json",
  ],
  [
    "桌面辅助文案",
    "apps/desktop/src/locales/",
    "text.zh-CN.json",
    "text.en.json",
  ],
  [
    "桌面·云盘",
    "apps/desktop/src/locales/",
    "drive.zh-CN.json",
    "drive.en.json",
  ],
  [
    "桌面·备忘录",
    "apps/desktop/src/locales/",
    "memos.zh-CN.json",
    "memos.en.json",
  ],
  [
    "桌面·共享文本",
    "apps/desktop/src/locales/",
    "shared-text.zh-CN.json",
    "shared-text.en.json",
  ],
  [
    "桌面·日程同步",
    "apps/desktop/src/locales/",
    "planner-sync.zh-CN.json",
    "planner-sync.en.json",
  ],
  [
    "桌面·远控",
    "apps/desktop/src/locales/",
    "remote.zh-CN.json",
    "remote.en.json",
  ],
  [
    "桌面·下载",
    "apps/desktop/src/locales/",
    "downloads.zh-CN.json",
    "downloads.en.json",
  ],
  [
    "共享组件·系统通知",
    "packages/ui/src/locales/",
    "system.zh-CN.json",
    "system.en.json",
  ],
  ["影视", "packages/media/src/locales/", "zh-CN.json", "en.json"],
  ["下载页", "apps/releases-web/src/locales/", "zh-CN.json", "en.json"],
  ["网页快传", "apps/quick-transfer-web/src/locales/", "zh-CN.json", "en.json"],
  ["浏览器插件", "apps/chrome-extension/src/locales/", "zh-CN.json", "en.json"],
] as const;

const root = new URL("../../", import.meta.url);

test("仓库里的每一对中英字典都登记在上面的名单里", async () => {
  const registered = new Set(
    DICTIONARIES.map(([, directory, zh]) => `${directory}${zh}`),
  );
  const found: string[] = [];
  for (const pattern of [
    "apps/*/src/locales/*zh-CN.json",
    "packages/*/src/locales/*zh-CN.json",
  ]) {
    for await (const path of new Bun.Glob(pattern).scan({
      cwd: fileURLToPath(root),
      onlyFiles: true,
    }))
      found.push(path.replaceAll("\\", "/"));
  }
  // 新加一组字典时把它登记进来：没有登记的那一对就没有人核对。
  expect(found.sort()).toEqual([...registered].sort());
});

// 英语复数可以有多个分支，但每个分支都必须与中文的变量契约对应。
for (const [name, directory, zh, en] of DICTIONARIES) {
  test(`${name}中英字典的键、插值与复数分支完整`, async () => {
    const source = entries(
      await Bun.file(new URL(directory + zh, root)).json(),
    );
    const target = entries(
      await Bun.file(new URL(directory + en, root)).json(),
    );
    expect([...new Set([...source.keys()].map(baseKey))].sort()).toEqual(
      [...new Set([...target.keys()].map(baseKey))].sort(),
    );
    for (const [key, text] of target) {
      expect(text.trim().length, key).toBeGreaterThan(0);
      const reference =
        source.get(key) ??
        source.get(baseKey(key)) ??
        source.get(`${baseKey(key)}_other`);
      expect(reference, key).toBeDefined();
      expect(variables(text), key).toEqual(variables(reference ?? ""));
      if (key.endsWith("_one"))
        expect(target.has(`${baseKey(key)}_other`), key).toBe(true);
    }
  });
}
