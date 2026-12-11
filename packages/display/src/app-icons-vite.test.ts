import { expect, test } from "bun:test";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { get, type IncomingHttpHeaders } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { build, createServer } from "vite";
import { appIconsPlugin } from "./app-icons-vite.ts";
import { appIconSvg } from "./brand.ts";

function readHttp(url: string | URL): Promise<{
  status: number | undefined;
  headers: IncomingHttpHeaders;
  body: string;
}> {
  return new Promise((resolve, reject) => {
    get(url, (response) => {
      let body = "";
      response.setEncoding("utf8");
      response.on("data", (chunk: string) => {
        body += chunk;
      });
      response.on("end", () =>
        resolve({
          status: response.statusCode,
          headers: response.headers,
          body,
        }),
      );
      response.on("error", reject);
    }).on("error", reject);
  });
}

function fixture() {
  const root = mkdtempSync(join(tmpdir(), "assemble-app-icons-"));
  writeFileSync(
    join(root, "index.html"),
    "<!doctype html><html><head><title>Icon test</title></head><body></body></html>",
  );
  return {
    root,
    cleanup() {
      if (!resolve(root).startsWith(resolve(tmpdir(), "assemble-app-icons-")))
        throw new Error("UNSAFE_TEST_DIRECTORY");
      rmSync(root, { recursive: true, force: true });
    },
  };
}

test("正式网页构建只引用白色点阵，保留子路径", async () => {
  const local = fixture();
  try {
    const result = await build({
      root: local.root,
      configFile: false,
      base: "/movies/",
      plugins: [appIconsPlugin()],
      logLevel: "silent",
      build: { write: false },
    });
    if (Array.isArray(result) || !("output" in result))
      throw new Error("BUILD_OUTPUT_MISSING");
    const html = result.output.find((file) => file.fileName === "index.html");
    const icon = result.output.find(
      (file) => file.fileName === "app-icon-white.svg",
    );
    expect(html?.type === "asset" ? String(html.source) : "").toContain(
      'href="/movies/app-icon-white.svg"',
    );
    expect(icon?.type === "asset" ? String(icon.source) : "").toBe(
      appIconSvg("production"),
    );
    expect(result.output.some((file) => file.fileName.includes("red"))).toBe(
      false,
    );
  } finally {
    local.cleanup();
  }
});

test("网页开发服务实际返回红色点阵，禁用 favicon 缓存", async () => {
  const local = fixture();
  const server = await createServer({
    root: local.root,
    configFile: false,
    base: "/admin/",
    plugins: [appIconsPlugin()],
    logLevel: "silent",
    optimizeDeps: { noDiscovery: true, include: [] },
    server: { host: "127.0.0.1", port: 0 },
  });
  try {
    await server.listen();
    const origin = server.resolvedUrls?.local[0];
    if (!origin) throw new Error("DEV_SERVER_ADDRESS_MISSING");
    const html = await readHttp(origin);
    expect(html.body).toContain('href="/admin/app-icon-red.svg"');
    const icon = await readHttp(new URL("app-icon-red.svg?fresh=1", origin));
    expect(icon.status).toBe(200);
    expect(icon.headers["content-type"]).toContain("image/svg+xml");
    expect(icon.headers["cache-control"]).toBe("no-store");
    expect(icon.body).toBe(appIconSvg("development"));
  } finally {
    await server.close();
    local.cleanup();
  }
});
