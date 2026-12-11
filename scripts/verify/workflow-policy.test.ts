import { expect, test } from "bun:test";
import { fileURLToPath } from "node:url";

const directory = fileURLToPath(
  new URL("../../.github/workflows/", import.meta.url),
);
const files = [
  ...new Bun.Glob("*.{yml,yaml}").scanSync({ cwd: directory }),
].sort();
function object(value: unknown): Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value))
    throw new Error("INVALID_WORKFLOW");
  return value as Record<string, unknown>;
}
test("所有自动流程只允许 production 推送，开发分支、标签和 PR 不触发", async () => {
  expect(files).toEqual(["release.yml", "server.yml", "verify.yml"]);
  for (const file of files) {
    const workflow = object(
      Bun.YAML.parse(await Bun.file(`${directory}/${file}`).text()),
    );
    expect(workflow.on).toEqual({ push: { branches: ["production"] } });
  }
});
test("生产分支只产出安装包，不自动发布正式更新或创建 GitHub Release", async () => {
  const workflow = object(
    Bun.YAML.parse(await Bun.file(`${directory}/release.yml`).text()),
  );
  expect(object(workflow.jobs).release).toBeUndefined();
  expect(workflow.permissions).toEqual({ contents: "read" });
  expect(object(workflow.env).ASSEMBLE_SERVER_ORIGIN).toBe(
    // biome-ignore lint/suspicious/noTemplateCurlyInString: 核对 GitHub 表达式原文，不在 JavaScript 中插值。
    "${{ vars.ASSEMBLE_SERVER_ORIGIN }}",
  );
});
