import { expect, test } from "bun:test";
import { createHash } from "node:crypto";
import en from "../_locales/en/messages.json";
import zh from "../_locales/zh_CN/messages.json";
import manifest from "../manifest.json";
import { NATIVE_HOST } from "./protocol";

test("安装清单自动加载顶层网页划词，仅按需授权视频网络检测", () => {
  expect(manifest.manifest_version).toBe(3);
  expect([...manifest.permissions].sort()).toEqual(
    [
      "activeTab",
      "scripting",
      "storage",
      "nativeMessaging",
      "contextMenus",
    ].sort(),
  );
  expect(manifest.optional_permissions).toEqual(["webRequest"]);
  expect([...manifest.host_permissions].sort()).toEqual([
    "http://*/*",
    "https://*/*",
  ]);
  expect(manifest.content_scripts).toEqual([
    {
      matches: ["http://*/*", "https://*/*"],
      js: ["clipper.js"],
      run_at: "document_idle",
      all_frames: false,
    },
  ]);
  for (const forbidden of [
    "optional_host_permissions",
    "externally_connectable",
    "web_accessible_resources",
  ])
    expect(Object.hasOwn(manifest, forbidden)).toBe(false);
  expect(manifest.content_security_policy.extension_pages).toContain(
    "script-src 'self'; object-src 'none'; connect-src 'self'",
  );
  expect(NATIVE_HOST).toBe("com.puzzlefuzzy.assemble");
  const id = createHash("sha256")
    .update(Buffer.from(manifest.key, "base64"))
    .digest("hex")
    .slice(0, 32)
    .replace(/[0-9a-f]/g, (value) =>
      String.fromCharCode(97 + Number.parseInt(value, 16)),
    );
  expect(id).toBe("mbdcafmapadhggadghdibebbgfpldhge");
  expect(manifest.default_locale).toBe("zh_CN");
  expect(Object.keys(en).sort()).toEqual(Object.keys(zh).sort());
  for (const value of [
    manifest.name,
    manifest.description,
    manifest.action.default_title,
  ]) {
    const key = /^__MSG_(\w+)__$/.exec(value)?.[1];
    expect(key).toBeDefined();
    expect(zh[key as keyof typeof zh]?.message).toBeTruthy();
    expect(en[key as keyof typeof en]?.message).toBeTruthy();
  }
});
