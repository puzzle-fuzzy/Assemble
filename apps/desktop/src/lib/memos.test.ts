import { expect, test } from "bun:test";
import { memoContentFromText, validMemoContent } from "./memos";

test("对话标题取首个非空行，正文原样保存，编辑不改旧标题", () => {
  const raw = "\n \t出门前的准备 🙂\n  身份证\t电脑\n";
  expect(memoContentFromText(raw)).toEqual({
    title: "出门前的准备 🙂",
    text: raw,
  });
  expect(memoContentFromText(raw, "旧标题").title).toBe("旧标题");
  const long = memoContentFromText(`${"字".repeat(199)}🙂后续\n正文`);
  expect(long.title).toHaveLength(199);
  expect(validMemoContent(long)).toBe(true);
  expect(validMemoContent(memoContentFromText("\n\t "))).toBe(false);
  expect(validMemoContent(memoContentFromText("正文\u0000"))).toBe(false);
  expect(validMemoContent(memoContentFromText("字".repeat(100_001)))).toBe(
    false,
  );
});
