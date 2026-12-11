import { expect, test } from "bun:test";
import samples from "../../../../crates/assemble-protocol/fixtures/web-downloads.json";
import { isPreview, isView } from "./api";

test("网页状态和解析结果通过 Rust 共用样本，不携带来源 URL、Cookie 或路径", () => {
  expect(isView(samples.view)).toBe(true);
  expect(isPreview(samples.preview)).toBe(true);
  for (const key of ["url", "cookie", "credential", "path", "folder"]) {
    expect(JSON.stringify(samples)).not.toContain(`"${key}":`);
  }
});
